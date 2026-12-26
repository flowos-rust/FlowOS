//! Filled and stroked straight-edge and cubic Bézier PDF paths (DeviceGray/RGB),
//! an intentionally strict vector-only subset. Unsupported text, clipping, images,
//! transparency or annotation cause refusal, not a misleading partial page.
use super::{coord, box_dims, dict_get, field, read_page_contents, reference,
    name_valid, Lex, Pdf, R, MAX_CONTENT, LIMIT, TREE_LIMIT};

const BAD_VECTOR:&str="PDF vector preview: unsupported drawing or page transform.";
const MAX_DIM:usize=768;
const MAX_EDGES:usize=512;
// Bound both subdivision and scan work independently of painted area.
// The write budget alone does not bound thin/off-page path scanning.
const MAX_CURVE_DEPTH:u8=12;
const CURVE_BUDGET:usize=16_384;
const SCAN_BUDGET:usize=4*1024*1024;
const MAX_PAINTS:usize=128;
const WRITE_BUDGET:usize=8*1024*1024;
const ONE:i64=1_000_000;
const LIMIT_COORD:i64=100_000*ONE;
const SUB:i64=256;
// Flatness in fitted pixel coordinates. The control polygon of the
// difference B(t)-line(t) has inner points 3*P1-2*P0-P3 and
// 3*P2-P0-2*P3, divided by 3. Bounding both coordinate errors bounds
// its entire convex hull, including loops and collinear backtracking.
// Midpoint integer truncation adds at most 1.5 subpixels per recursion
// level, so the fitted approximation is comfortably below 1/4 pixel.
const CURVE_EPS:i64=SUB/8;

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
        paths:[EMPTY_PATH;MAX_EDGES],n_paths:0,path_start:0,closed:false,drawn:false,degenerate:false,
        curve_budget:CURVE_BUDGET,scan_budget:SCAN_BUDGET,
    };
    painter.program(&scratch[..total])?;
    Ok((width,height))
}

#[derive(Clone,Copy)]
struct State {m:[i64;6],rgb:[u8;3],stroke:[u8;3],width:i64,cap:u8,join:u8,miter:i64}
const INITIAL:State=State{m:[ONE,0,0,ONE,0,0],rgb:[0,0,0],stroke:[0,0,0],
    width:ONE,cap:0,join:0,miter:10*ONE};
#[derive(Clone,Copy)]
struct Subpath {start:u16,end:u16,closed:bool}
const EMPTY_PATH:Subpath=Subpath{start:0,end:0,closed:false};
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
    curve_budget:usize,scan_budget:usize,
    paths:[Subpath;MAX_EDGES],n_paths:usize,path_start:usize,
    closed:bool,drawn:bool,degenerate:bool,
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
        self.edge(a,b)?;self.last=Some(b);self.closed=true;Ok(())
    }
    // Capture explicit stroke edges before adding the implicit closing edge
    // used by fill. A PDF move starts a new path; stroke must not connect it.
    fn finish_subpath(&mut self)->R<()>{
        let (Some(first),Some(last))=(self.first,self.last)else{return Ok(())};
        if self.path_start<self.n_edges{
            *self.paths.get_mut(self.n_paths).ok_or(LIMIT)?=Subpath{
                start:self.path_start as u16,end:self.n_edges as u16,closed:self.closed,
            };
            self.n_paths+=1;
        }else if self.drawn||self.closed{
            self.degenerate=true;
        }
        self.edge(last,first)?;
        Ok(())
    }
    fn start(&mut self,p:Point)->R<()>{
        self.finish_subpath()?;
        self.first=Some(p);self.last=Some(p);self.closed=false;self.drawn=false;
        self.path_start=self.n_edges;
        self.move_budget+=1;
        if self.move_budget>MAX_EDGES{return Err(LIMIT)}
        Ok(())
    }
    fn line(&mut self,p:Point)->R<()>{
        let a=self.last.ok_or(BAD_VECTOR)?;
        if self.closed{return Err(BAD_VECTOR)}
        self.edge(a,p)?;self.last=Some(p);self.drawn=true;Ok(())
    }
    fn midpoint(a:Point,b:Point)->Point{
        Point{x:(a.x+b.x)/2,y:(a.y+b.y)/2}
    }
    fn flat(a:Point,b:Point,c:Point,d:Point)->bool{
        let close=|a:i64,b:i64,c:i64,d:i64|
            (3*b-2*a-d).abs()<=3*CURVE_EPS &&
            (3*c-a-2*d).abs()<=3*CURVE_EPS;
        close(a.x,b.x,c.x,d.x)&&close(a.y,b.y,c.y,d.y)
    }
    // Split in transformed fitted coordinates so the flatness tolerance is
    // expressed in output pixels, including affine-scaled or rotated curves.
    // All Point coordinates are already limited to ±1e9; midpoint and
    // flatness arithmetic therefore fit i64, even for malformed input.
    fn flatten(&mut self,a:Point,b:Point,c:Point,d:Point,depth:u8)->R<()>{
        self.curve_budget=self.curve_budget.checked_sub(1).ok_or(LIMIT)?;
        if Self::flat(a,b,c,d){return self.edge(a,d)}
        if depth==MAX_CURVE_DEPTH{return Err(LIMIT)}
        let ab=Self::midpoint(a,b);
        let bc=Self::midpoint(b,c);
        let cd=Self::midpoint(c,d);
        let abc=Self::midpoint(ab,bc);
        let bcd=Self::midpoint(bc,cd);
        let mid=Self::midpoint(abc,bcd);
        self.flatten(a,ab,abc,mid,depth+1)?;
        self.flatten(mid,bcd,cd,d,depth+1)
    }
    fn cubic(&mut self,b:Point,c:Point,d:Point)->R<()>{
        let a=self.last.ok_or(BAD_VECTOR)?;
        if self.closed{return Err(BAD_VECTOR)}
        self.flatten(a,b,c,d,0)?;
        self.last=Some(d);self.drawn=true;Ok(())
    }
    fn clear(&mut self){
        self.first=None;self.last=None;self.n_edges=0;self.move_budget=0;
        self.n_paths=0;self.path_start=0;self.closed=false;self.drawn=false;self.degenerate=false;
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
    fn paint(&mut self,fill:bool,stroke:bool,even_odd:bool)->R<()>{
        self.finish_subpath()?;
        self.painted+=1;
        if self.painted>MAX_PAINTS{return Err(LIMIT)}
        if fill{
            raster_edges(&self.edges[..self.n_edges],self.pixels,self.width,self.height,
                self.state.rgb,even_odd,&mut self.budget,&mut self.scan_budget)?;
        }
        if stroke{self.stroke()?;}
        self.clear();Ok(())
    }
    // Stroke subset: uniform scale + rotation/reflection (similarity)
    // in PDF user space; nonuniform/sheared transforms require a full
    // offset-outline transform and are refused instead of approximated.
    fn stroke_radius(&self)->R<i64>{
        let [a,b,c,d,_,_]=self.state.m;
        let ax=a as i128;let ay=b as i128;
        let bx=c as i128;let by=d as i128;
        let scale2=ax*ax+ay*ay;
        let other=bx*bx+by*by;
        if scale2==0 || (scale2-other).abs()>scale2/100_000 ||
            (ax*bx+ay*by).abs()>scale2/100_000{return Err(BAD_VECTOR)}
        if self.state.width<=0{return Err(BAD_VECTOR)} // hairline not yet supported
        let scale=(scale2 as u128).isqrt() as i128;
        let numerator=self.state.width as i128*scale*SUB as i128;
        let rx=numerator*self.width as i128/(2*ONE as i128*self.media[0] as i128);
        let ry=numerator*self.height as i128/(2*ONE as i128*self.media[1] as i128);
        // Fitted pixel dimensions are integer-rounded. A circular offset
        // is accepted only when this rounding changes its horizontal and
        // vertical radii by no more than half a fitted pixel.
        if (rx-ry).abs()>SUB as i128/2{return Err(BAD_VECTOR)}
        let radius=(rx+ry)/2;
        if radius<1||radius>512*SUB as i128{return Err(LIMIT)}
        Ok(radius as i64)
    }
    fn polygon(&mut self,points:&[Point])->R<()>{
        let mut edges=[EMPTY_EDGE;4];
        if points.len()<3||points.len()>4{return Err(BAD_VECTOR)}
        for (i,a) in points.iter().enumerate(){
            edges[i]=Edge{a:*a,b:points[(i+1)%points.len()]};
        }
        raster_edges(&edges[..points.len()],self.pixels,self.width,self.height,self.state.stroke,
            false,&mut self.budget,&mut self.scan_budget)
    }
    fn circle(&mut self,p:Point,r:i64)->R<()>{
        let lo=center_ceil(p.y-r,self.height);let hi=center_ceil(p.y+r,self.height);
        self.scan_budget=self.scan_budget.checked_sub(hi-lo).ok_or(LIMIT)?;
        for row in lo..hi{
            let dy=row as i64*SUB+SUB/2-p.y;
            let n=r*r-dy*dy;
            if n<=0{continue}
            let dx=(n as u64).isqrt() as i64;
            let l=center_ceil(p.x-dx,self.width);let right=center_ceil(p.x+dx,self.width);
            self.budget=self.budget.checked_sub(right.saturating_sub(l)).ok_or(LIMIT)?;
            for dest in self.pixels[(row*self.width+l)*3..(row*self.width+right)*3].chunks_exact_mut(3){
                dest.copy_from_slice(&self.state.stroke);
            }
        }
        Ok(())
    }
    fn segment(&mut self,e:Edge,r:i64,start_cap:bool,end_cap:bool)->R<()>{
        let n=normal(e,r)?;
        let mut a=e.a;let mut b=e.b;
        // Butt=0, round=1, projecting square=2.
        let tangent=Point{x:n.y,y:-n.x};
        if self.state.cap==2{
            if start_cap{a=sub(a,tangent);}
            if end_cap{b=add(b,tangent);}
        }
        self.polygon(&[add(a,n),add(b,n),sub(b,n),sub(a,n)])?;
        if self.state.cap==1{
            if start_cap{self.circle(e.a,r)?;}
            if end_cap{self.circle(e.b,r)?;}
        }
        Ok(())
    }
    fn join(&mut self,a:Edge,b:Edge,r:i64)->R<()>{
        if a.b!=b.a{return Err(BAD_VECTOR)}
        let p=a.b;
        let da=sub(a.b,a.a);let db=sub(b.b,b.a);
        let turn=cross(da,db);
        if self.state.join==1{
            // The union of the strips and a disk creates the round outer
            // join, without alpha accumulation (opaque device colors only).
            if turn!=0||dot(da,db)<0{self.circle(p,r)?;}
            return Ok(())
        }
        if turn==0{return Ok(())}
        let mut n1=normal(a,r)?;let mut n2=normal(b,r)?;
        if turn>0{n1=neg(n1);n2=neg(n2);}
        let left=add(p,n1);let right=add(p,n2);
        // Miter=0, round=1, bevel=2. Solve the offset line intersection in
        // i128 and limit before narrowing/squaring; near parallel segments
        // cannot produce an unbounded miter or arithmetic overflow.
        if self.state.join==0{
            let numerator=cross(sub(n2,n1),db);
            let mx=n1.x as i128+da.x as i128*numerator/turn;
            let my=n1.y as i128+da.y as i128*numerator/turn;
            let limit=r as i128*self.state.miter as i128/ONE as i128;
            if mx.abs()<=limit&&my.abs()<=limit&&mx*mx+my*my<=limit*limit{
                return self.polygon(&[p,left,add(p,Point{x:mx as i64,y:my as i64}),right])
            }
        }
        self.polygon(&[p,left,right])
    }
    fn stroke(&mut self)->R<()>{
        let r=self.stroke_radius()?;
        // Degenerate isolated subpaths need a round dot; do not present a
        // silently incomplete page for that special case.
        if self.degenerate&&self.state.cap==1{return Err(BAD_VECTOR)}
        for i in 0..self.n_paths{
            let Subpath{start,end,closed}=self.paths[i];
            let start=start as usize;let end=end as usize;
            for j in start..end{
                self.segment(self.edges[j],r,!closed&&j==start,!closed&&j+1==end)?;
                if j+1<end{self.join(self.edges[j],self.edges[j+1],r)?;}
            }
            if closed{self.join(self.edges[end-1],self.edges[start],r)?;}
        }
        Ok(())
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
                b"cm" if self.first.is_none()=>{self.concatenate(Self::numbers(a)?)?;}
                b"g" if self.first.is_none()=>{let [v]=Self::numbers(a)?;self.state.rgb=[Self::color(v)?;3];}
                b"rg" if self.first.is_none()=>{let [r,g,b]=Self::numbers(a)?;
                    self.state.rgb=[Self::color(r)?,Self::color(g)?,Self::color(b)?];}
                b"G" if self.first.is_none()=>{let [v]=Self::numbers(a)?;self.state.stroke=[Self::color(v)?;3];}
                b"RG" if self.first.is_none()=>{let [r,g,b]=Self::numbers(a)?;
                    self.state.stroke=[Self::color(r)?,Self::color(g)?,Self::color(b)?];}
                b"w" if self.first.is_none()=>{let [v]=Self::numbers(a)?;
                    if !(0..=100_000*ONE).contains(&v){return Err(BAD_VECTOR)}
                    self.state.width=v;}
                b"J"|b"j" if self.first.is_none()=>{let [v]=Self::numbers(a)?;
                    if ![0,ONE,2*ONE].contains(&v){return Err(BAD_VECTOR)}
                    if token==b"J"{self.state.cap=(v/ONE) as u8}else{self.state.join=(v/ONE) as u8}}
                b"M" if self.first.is_none()=>{let [v]=Self::numbers(a)?;
                    if !(ONE..=100*ONE).contains(&v){return Err(BAD_VECTOR)}
                    self.state.miter=v;}
                b"m"=>{let [x,y]=Self::numbers(a)?;self.start(self.transformed(x,y)?)?;}
                b"l"=>{let [x,y]=Self::numbers(a)?;self.line(self.transformed(x,y)?)?;}
                b"c"=>{let [x1,y1,x2,y2,x3,y3]=Self::numbers(a)?;
                    self.cubic(self.transformed(x1,y1)?,self.transformed(x2,y2)?,
                        self.transformed(x3,y3)?)?;}
                b"v"=>{let [x2,y2,x3,y3]=Self::numbers(a)?;
                    let first=self.last.ok_or(BAD_VECTOR)?;
                    self.cubic(first,self.transformed(x2,y2)?,self.transformed(x3,y3)?)?;}
                b"y"=>{let [x1,y1,x3,y3]=Self::numbers(a)?;
                    let last=self.transformed(x3,y3)?;
                    self.cubic(self.transformed(x1,y1)?,last,last)?;}
                b"h" if n==0=>self.close()?,
                b"re"=>{let [x,y,w,h]=Self::numbers(a)?;self.rectangle(x,y,w,h)?;}
                b"f"|b"F" if n==0=>self.paint(true,false,false)?,
                b"f*" if n==0=>self.paint(true,false,true)?,
                b"S" if n==0=>self.paint(false,true,false)?,
                b"s" if n==0=>{self.close()?;self.paint(false,true,false)?;}
                b"B"|b"B*" if n==0=>self.paint(true,true,token==b"B*")?,
                b"b"|b"b*" if n==0=>{self.close()?;self.paint(true,true,token==b"b*")?;}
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

fn add(a:Point,b:Point)->Point{Point{x:a.x+b.x,y:a.y+b.y}}
fn sub(a:Point,b:Point)->Point{Point{x:a.x-b.x,y:a.y-b.y}}
fn neg(a:Point)->Point{Point{x:-a.x,y:-a.y}}
fn dot(a:Point,b:Point)->i128{a.x as i128*b.x as i128+a.y as i128*b.y as i128}
fn cross(a:Point,b:Point)->i128{a.x as i128*b.y as i128-a.y as i128*b.x as i128}
fn normal(e:Edge,r:i64)->R<Point>{
    let d=sub(e.b,e.a);
    // Additional fixed precision avoids exaggerating offsets for very
    // short flattened curve edges; all products fit i128.
    let scaled=(dot(d,d) as u128*1_000_000_000_000).isqrt() as i128;
    if scaled==0{return Err(BAD_VECTOR)}
    Ok(Point{x:(-d.y as i128*r as i128*1_000_000/scaled) as i64,
        y:(d.x as i128*r as i128*1_000_000/scaled) as i64})
}
fn raster_edges(edges:&[Edge],pixels:&mut[u8],width:usize,height:usize,
    rgb:[u8;3],even_odd:bool,budget:&mut usize,scan_budget:&mut usize)->R<()>{
        let mut min_y=i64::MAX;let mut max_y=i64::MIN;
        for e in edges{
            min_y=min_y.min(e.a.y).min(e.b.y);
            max_y=max_y.max(e.a.y).max(e.b.y);
        }
        if min_y<max_y {
            let lo=center_ceil(min_y,height);
            let hi=center_ceil(max_y,height);
            *scan_budget=scan_budget.checked_sub(
                (hi-lo).checked_mul(edges.len()).ok_or(LIMIT)?).ok_or(LIMIT)?;
            // Reuse the bounded crossing array: only entries below n
            // are read and every one is overwritten on each scanline.
            // This avoids repeatedly clearing 512 slots for each small
            // stroke polygon, preserving the scan-work bound in practice.
            let mut hits=[(0i64,0i32);MAX_EDGES];
            for row in lo..hi {
                let y=row as i64*SUB+SUB/2;
                // Half-open edge crossing at each pixel-center scanline;
                // horizontal edges contribute no crossings.
                let mut n=0;
                for e in edges{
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
                        let l=center_ceil(previous,width);
                        let r=center_ceil(x,width);
                        let count=r.saturating_sub(l);
                        *budget=budget.checked_sub(count).ok_or(LIMIT)?;
                        for dest in pixels[(row*width+l)*3..(row*width+r)*3].chunks_exact_mut(3){
                            dest.copy_from_slice(&rgb);
                        }
                    }
                    while i<n&&hits[i].0==x {winding+=hits[i].1;i+=1;}
                    previous=x;
                }
                if winding!=0{return Err(BAD_VECTOR)}
            }
        }
    Ok(())
}

fn center_ceil(v:i64,max:usize)->usize{
    ((v-SUB/2+SUB-1).div_euclid(SUB)).clamp(0,max as i64) as usize
}
