//! Filled straight-edge PDF paths (DeviceGray/RGB), an intentionally strict
//! vector-only subset. Unsupported text, strokes, curves, clipping, images,
//! transparency or annotation cause refusal, not a misleading partial page.
use super::{coord, box_dims, dict_get, field, read_page_contents, reference,
    name_valid, Lex, Pdf, R, MAX_CONTENT, LIMIT, TREE_LIMIT};

const BAD_VECTOR:&str="PDF vector preview: unsupported drawing or page transform.";
const MAX_DIM:usize=768;
const MAX_EDGES:usize=128;
const MAX_PAINTS:usize=128;
const WRITE_BUDGET:usize=8*1024*1024;
const ONE:i64=1_000_000;
const LIMIT_COORD:i64=100_000*ONE;
const SUB:i64=256;

pub struct VectorPage {
    pub count:usize,
    pub dimensions:R<(usize,usize)>,
}

pub fn page_vector(data:&[u8],index:usize,scratch:&mut[u8],pixels:&mut[u8])->R<VectorPage> {
    if scratch.len()<MAX_CONTENT {return Err(LIMIT)}
    let pdf=Pdf::parse(data)?;
    let (page,count)=pdf.page(index)?;
    Ok(VectorPage{count,dimensions:render(&pdf,page,&mut scratch[..MAX_CONTENT],pixels)})
}

fn render(pdf:&Pdf<'_>,page:&[u8],scratch:&mut[u8],pixels:&mut[u8])->R<(usize,usize)>{
    let media=box_dims(pdf.resolved(field(page,b"/MediaBox")?)?)?;
    if media[0]!=0||media[1]!=0||media[2]<ONE||media[3]<ONE {return Err(BAD_VECTOR)}
    // Inherited clipping/rotation, groups and annotations can change visible
    // output. Reject them unless the geometric transform is a no-op.
    let mut node=page;
    for level in 0..16 {
        for key in [b"/Group".as_slice(),b"/Annots",b"/UserUnit",b"/OC"] {
            if dict_get(node,key)?.is_some(){return Err(BAD_VECTOR)}
        }
        if let Some(v)=dict_get(node,b"/Rotate")? {
            if coord(pdf.resolved(v)?)?!=0{return Err(BAD_VECTOR)}
        }
        if let Some(v)=dict_get(node,b"/CropBox")?{
            if box_dims(pdf.resolved(v)?)?!=media{return Err(BAD_VECTOR)}
        }
        if let Some(resources)=dict_get(node,b"/Resources")? {
            let resources=pdf.resolved(resources)?;
            // Default device spaces can override even rg/g operators.
            if dict_get(resources,b"/ColorSpace")?.is_some(){return Err(BAD_VECTOR)}
        }
        let Some(parent)=dict_get(node,b"/Parent")? else{break};
        if level==15{return Err(TREE_LIMIT)}
        node=pdf.plain(reference(parent)?)?;
    }
    let longest=media[2].max(media[3]) as i128;
    let width=((media[2] as i128*MAX_DIM as i128/longest) as usize).max(1);
    let height=((media[3] as i128*MAX_DIM as i128/longest) as usize).max(1);
    let size=width*height*3;
    let pixels=pixels.get_mut(..size).ok_or(LIMIT)?;
    pixels.fill(255);
    let total=read_page_contents(pdf,page,scratch)?;
    let mut painter=Painter{
        pixels,width,height,media:[media[2],media[3]],state:INITIAL,
        stack:[INITIAL;16],depth:0,edges:[EMPTY_EDGE;MAX_EDGES],n_edges:0,
        first:None,last:None,move_budget:0,painted:0,budget:WRITE_BUDGET,
    };
    painter.program(&scratch[..total])?;
    Ok((width,height))
}

#[derive(Clone,Copy)]
struct State {m:[i64;6],rgb:[u8;3]}
const INITIAL:State=State{m:[ONE,0,0,ONE,0,0],rgb:[0,0,0]};
#[derive(Clone,Copy,PartialEq)]
struct Point{x:i64,y:i64}
#[derive(Clone,Copy)]
struct Edge{a:Point,b:Point}
const ZERO_POINT:Point=Point{x:0,y:0};
const EMPTY_EDGE:Edge=Edge{a:ZERO_POINT,b:ZERO_POINT};
fn narrow(v:i128)->R<i64>{
    if v.abs()>LIMIT_COORD as i128 {Err(BAD_VECTOR)}else{Ok(v as i64)}
}
fn product(a:i64,b:i64,c:i64,d:i64,translate:i64)->R<i64>{
    narrow((a as i128*b as i128+c as i128*d as i128)/ONE as i128+translate as i128)
}

struct Painter<'a>{
    pixels:&'a mut[u8],width:usize,height:usize,media:[i64;2],
    state:State,stack:[State;16],depth:usize,
    edges:[Edge;MAX_EDGES],n_edges:usize,first:Option<Point>,last:Option<Point>,
    move_budget:usize,painted:usize,budget:usize,
}
impl Painter<'_>{
    fn transformed(&self,x:i64,y:i64)->R<Point>{
        let [a,b,c,d,e,f]=self.state.m;
        let px=product(a,x,c,y,e)? as i128*self.width as i128*SUB as i128/self.media[0] as i128;
        let py=self.height as i128*SUB as i128-
            product(b,x,d,y,f)? as i128*self.height as i128*SUB as i128/self.media[1] as i128;
        if px.abs()>1_000_000_000||py.abs()>1_000_000_000{return Err(BAD_VECTOR)}
        Ok(Point{x:px as i64,y:py as i64})
    }
    fn concatenate(&mut self,m:[i64;6])->R<()>{
        let [a,b,c,d,e,f]=self.state.m;
        let [g,h,i,j,k,l]=m;
        self.state.m=[product(a,g,c,h,0)?,product(b,g,d,h,0)?,
            product(a,i,c,j,0)?,product(b,i,d,j,0)?,
            product(a,k,c,l,e)?,product(b,k,d,l,f)?];
        Ok(())
    }
    fn edge(&mut self,a:Point,b:Point)->R<()>{
        if a==b{return Ok(())}
        *self.edges.get_mut(self.n_edges).ok_or(LIMIT)?=Edge{a,b};
        self.n_edges+=1;Ok(())
    }
    fn close(&mut self)->R<()>{
        let (Some(a),Some(b))=(self.last,self.first)else{return Err(BAD_VECTOR)};
        self.edge(a,b)?;self.last=Some(b);Ok(())
    }
    fn start(&mut self,p:Point)->R<()>{
        if self.last.is_some(){self.close()?;}
        self.first=Some(p);self.last=Some(p);
        self.move_budget+=1;
        if self.move_budget>MAX_EDGES{return Err(LIMIT)}
        Ok(())
    }
    fn line(&mut self,p:Point)->R<()>{
        let a=self.last.ok_or(BAD_VECTOR)?;
        self.edge(a,p)?;self.last=Some(p);Ok(())
    }
    fn clear(&mut self){
        self.first=None;self.last=None;self.n_edges=0;self.move_budget=0;
    }
    fn rectangle(&mut self,x:i64,y:i64,w:i64,h:i64)->R<()>{
        let x2=narrow(x as i128+w as i128)?;
        let y2=narrow(y as i128+h as i128)?;
        self.start(self.transformed(x,y)?)?;
        self.line(self.transformed(x2,y)?)?;
        self.line(self.transformed(x2,y2)?)?;
        self.line(self.transformed(x,y2)?)?;
        self.close()
    }
    fn paint(&mut self,even_odd:bool)->R<()>{
        if self.last.is_some(){self.close()?}
        self.painted+=1;
        if self.painted>MAX_PAINTS{return Err(LIMIT)}
        let mut min_y=i64::MAX;let mut max_y=i64::MIN;
        for e in &self.edges[..self.n_edges]{
            min_y=min_y.min(e.a.y).min(e.b.y);
            max_y=max_y.max(e.a.y).max(e.b.y);
        }
        if min_y<max_y {
            let lo=center_ceil(min_y,self.height);
            let hi=center_ceil(max_y,self.height);
            for row in lo..hi {
                let y=row as i64*SUB+SUB/2;
                // Half-open edge crossing at each pixel-center scanline;
                // horizontal edges contribute no crossings.
                let mut hits=[(0i64,0i32);MAX_EDGES];
                let mut n=0;
                for e in &self.edges[..self.n_edges]{
                    if (e.a.y<=y&&y<e.b.y)||(e.b.y<=y&&y<e.a.y){
                        let x=e.a.x as i128+(y-e.a.y) as i128*(e.b.x-e.a.x) as i128/
                            (e.b.y-e.a.y) as i128;
                        hits[n]=(x as i64,if e.b.y>e.a.y{1}else{-1});n+=1;
                    }
                }
                hits[..n].sort_unstable_by_key(|v|v.0);
                let mut winding=0i32;let mut previous=0i64;
                let mut i=0;
                while i<n {
                    let x=hits[i].0;
                    if if even_odd {winding.rem_euclid(2)!=0}else{winding!=0}{
                        let l=center_ceil(previous,self.width);
                        let r=center_ceil(x,self.width);
                        let count=r.saturating_sub(l);
                        self.budget=self.budget.checked_sub(count).ok_or(LIMIT)?;
                        for dest in self.pixels[(row*self.width+l)*3..(row*self.width+r)*3].chunks_exact_mut(3){
                            dest.copy_from_slice(&self.state.rgb);
                        }
                    }
                    while i<n&&hits[i].0==x {winding+=hits[i].1;i+=1;}
                    previous=x;
                }
                if winding!=0{return Err(BAD_VECTOR)}
            }
        }
        self.clear();Ok(())
    }
    fn numbers<const N:usize>(args:&[&[u8]])->R<[i64;N]>{
        if args.len()!=N{return Err(BAD_VECTOR)}
        let mut result=[0;N];
        for (dst,arg) in result.iter_mut().zip(args){*dst=coord(arg)?;}
        Ok(result)
    }
    fn color(v:i64)->R<u8>{
        if !(0..=ONE).contains(&v){return Err(BAD_VECTOR)}
        Ok(((v*255+ONE/2)/ONE) as u8)
    }
    fn program(&mut self,data:&[u8])->R<()>{
        let mut lex=Lex::new(data);
        let mut args=[&b""[..];6];let mut n=0;
        let mut in_text=false;
        let mut tokens=0;
        while {lex.skip();lex.at<lex.b.len()}{
            tokens+=1;
            if tokens>16_384{return Err(LIMIT)}
            let token=lex.next()?;
            if coord(token).is_ok()||token.first()==Some(&b'/'){
                *args.get_mut(n).ok_or(BAD_VECTOR)?=token;n+=1;continue
            }
            let a=&args[..n];
            if in_text{
                // ReportLab emits an empty initial text object to set font
                // and leading. No text is painted by these operators.
                match token{
                    b"Tf" if n==2 && name_valid(a[0]).is_ok() && coord(a[1]).is_ok()=>{},
                    b"TL"=>{Self::numbers::<1>(a)?;},
                    b"ET" if n==0=>{in_text=false;},
                    _=>return Err(BAD_VECTOR),
                }
                n=0;continue
            }
            match token{
                b"BT" if n==0&&self.first.is_none()=>in_text=true,
                b"q" if n==0&&self.first.is_none()=>{
                    *self.stack.get_mut(self.depth).ok_or(LIMIT)?=self.state;
                    self.depth+=1;
                }
                b"Q" if n==0&&self.first.is_none()=>{
                    self.depth=self.depth.checked_sub(1).ok_or(BAD_VECTOR)?;
                    self.state=self.stack[self.depth];
                }
                b"cm"=>{self.concatenate(Self::numbers(a)?)?;}
                b"g"=>{let [v]=Self::numbers(a)?;self.state.rgb=[Self::color(v)?;3];}
                b"rg"=>{let [r,g,b]=Self::numbers(a)?;
                    self.state.rgb=[Self::color(r)?,Self::color(g)?,Self::color(b)?];}
                b"m"=>{let [x,y]=Self::numbers(a)?;self.start(self.transformed(x,y)?)?;}
                b"l"=>{let [x,y]=Self::numbers(a)?;self.line(self.transformed(x,y)?)?;}
                b"h" if n==0=>self.close()?,
                b"re"=>{let [x,y,w,h]=Self::numbers(a)?;self.rectangle(x,y,w,h)?;}
                b"f"|b"F" if n==0=>self.paint(false)?,
                b"f*" if n==0=>self.paint(true)?,
                b"n" if n==0=>self.clear(),
                _=>return Err(BAD_VECTOR),
            }
            n=0;
        }
        if n!=0||in_text||self.depth!=0||self.first.is_some()||self.painted==0{
            return Err(BAD_VECTOR)
        }
        Ok(())
    }
}

fn center_ceil(v:i64,max:usize)->usize{
    ((v-SUB/2+SUB-1).div_euclid(SUB)).clamp(0,max as i64) as usize
}
