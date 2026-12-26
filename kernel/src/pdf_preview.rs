//! A bounded, read-only multi-page text-operator preview, not a PDF renderer.
//! Classic xref tables with bounded incremental revisions, ordinary page trees, direct or indirect
//! stream lengths, unfiltered, zlib FlateDecode, ASCII85/ASCIIHex page content. ASCII strings
//! in BT/ET Tj, TJ, ' and " are extracted in stream order; font encodings,
//! positioning, general images/XObjects, encryption and complete rendering are not supported.
//! A separate bounded page_jpeg API identifies a full-page baseline JPEG XObject.
//! Never executes anything from a PDF. All input and scratch are caller-bounded.

use super::browser;
pub const MAX_PDF: usize = 2 * 1024 * 1024;
/// Image stream and decoded pixel limits, independent of text limits.
pub const MAX_JPEG_BYTES:usize=512*1024;
pub const MAX_JPEG_PIXELS:usize=4_000_000;
pub const MAX_CONTENT: usize = 64 * 1024;
const MAX_OBJS: usize = 1024;
pub const MAX_PAGES: usize = 256;
const BAD: &str = "PDF preview refused: damaged or unsupported PDF structure.";
const UNSUPPORTED: &str = "PDF preview: xref streams, encryption or unsupported xref revisions.";
const STREAM: &str = "PDF preview: unsupported or damaged page content stream.";
const LIMIT: &str = "PDF preview: page content or extracted text exceeds its limit.";
const TREE_LIMIT: &str = "PDF preview: page tree exceeds 256 pages or 16 levels.";
const PAGE_RANGE: &str = "PDF preview: page number is outside the document.";
type R<T> = Result<T, &'static str>;

fn white(b: u8) -> bool { matches!(b, 0 | 9 | 10 | 12 | 13 | 32) }
fn delim(b: u8) -> bool { white(b) || b"()<>[]{}/%".contains(&b) }
fn number(b: &[u8]) -> R<usize> {
    if b.is_empty() || !b.iter().all(u8::is_ascii_digit) { return Err(BAD) }
    b.iter().try_fold(0usize, |n, &d| n.checked_mul(10)?.checked_add((d-b'0') as usize)).ok_or(BAD)
}
fn hex(b: u8) -> R<u8> {
    match b { b'0'..=b'9'=>Ok(b-b'0'),b'A'..=b'F'=>Ok(b-b'A'+10),b'a'..=b'f'=>Ok(b-b'a'+10),_=>Err(BAD) }
}
// PDF names can encode any non-NUL byte as #hh. Validate every name
// during lexing and compare decoded spellings, including security keys.
fn name_valid(b:&[u8])->R<()> {
    if b.first()!=Some(&b'/'){return Err(BAD)}
    let mut i=1;
    while i<b.len(){
        if b[i]==b'#' {
            let h=hex(*b.get(i+1).ok_or(BAD)?)?;
            let l=hex(*b.get(i+2).ok_or(BAD)?)?;
            if h<<4|l==0{return Err(BAD)}
            i+=3;
        }else{i+=1;}
    }
    Ok(())
}
fn name_byte(b:&[u8],i:&mut usize)->Option<u8>{
    let mut d=*b.get(*i)?;*i+=1;
    if d==b'#'{
        let h=hex(*b.get(*i)?).ok()?;
        let l=hex(*b.get(*i+1)?).ok()?;
        d=h<<4|l;*i+=2;
    }
    Some(d)
}
fn name_eq(b:&[u8],expected:&[u8])->bool{
    if name_valid(b).is_err()||name_valid(expected).is_err(){return false}
    let (mut i,mut j)=(1,1);
    while i<b.len()||j<expected.len(){
        match(name_byte(b,&mut i),name_byte(expected,&mut j)){
            (Some(a),Some(b))if a==b=>{},
            _=>return false,
        }
    }
    true
}
#[derive(Clone, Copy)]
struct Lex<'a> { b: &'a [u8], at: usize }
impl<'a> Lex<'a> {
    fn new(b: &'a [u8]) -> Self { Self{b,at:0} }
    fn skip(&mut self) {
        while let Some(&c)=self.b.get(self.at) {
            if white(c) { self.at+=1; }
            else if c==b'%' {
                while let Some(&x)=self.b.get(self.at) {
                    if x==b'\r'||x==b'\n' { break }
                    self.at+=1;
                }
            } else { break }
        }
    }
    fn next(&mut self) -> R<&'a [u8]> {
        self.skip();
        let start=self.at;
        let c=*self.b.get(self.at).ok_or(BAD)?;
        self.at+=1;
        match c {
            b'(' => {
                let mut depth=1;
                while depth!=0 {
                    let d=*self.b.get(self.at).ok_or(BAD)?; self.at+=1;
                    match d {
                        b'\\' => { let d=*self.b.get(self.at).ok_or(BAD)?; self.at+=1;
                            if d==b'\r' && self.b.get(self.at)==Some(&b'\n') { self.at+=1; } }
                        b'(' => { depth+=1; if depth>32 { return Err(BAD) } }
                        b')' => depth-=1, _=>{}
                    }
                }
            }
            b'<' => {
                if self.b.get(self.at)==Some(&b'<') { self.at+=1 }
                else {
                    while let Some(&d)=self.b.get(self.at) {
                        self.at+=1;
                        if d==b'>' { return Ok(&self.b[start..self.at]) }
                        if !white(d) { hex(d)?; }
                    }
                    return Err(BAD)
                }
            }
            b'>' => { if self.b.get(self.at)!=Some(&b'>') { return Err(BAD) } self.at+=1; }
            b'[' | b']' => {},
            b')' | b'{' | b'}' => return Err(BAD),
            _ => {
                while self.b.get(self.at).is_some_and(|&x| !delim(x)) { self.at+=1; }
                if c==b'/' {name_valid(&self.b[start..self.at])?;}
            }
        }
        Ok(&self.b[start..self.at])
    }
    fn expect(&mut self, expected: &[u8]) -> R<()> { if self.next()?==expected { Ok(()) } else { Err(BAD) } }
    fn value(&mut self, depth: usize) -> R<&'a [u8]> {
        if depth>16 { return Err(BAD) }
        self.skip();
        let start=self.at;
        let tok=self.next()?;
        match tok {
            b"<<" => loop {
                let key=self.next()?;
                if key==b">>" { break }
                if key.len()<2 || key[0]!=b'/' { return Err(BAD) }
                self.value(depth+1)?;
            },
            b"[" => loop {
                let mut look=*self;
                if look.next()?==b"]" { *self=look; break }
                self.value(depth+1)?;
            },
            b"]" | b">>" => return Err(BAD),
            _ if number(tok).is_ok() => {
                let mut look=*self;
                if look.next().ok().and_then(|x| number(x).ok()).is_some()
                    && look.next().ok()==Some(b"R".as_slice()) { *self=look; }
            }
            _=>{}
        }
        Ok(&self.b[start..self.at])
    }
}
fn dict_get<'a>(dict: &'a [u8], name: &[u8]) -> R<Option<&'a [u8]>> {
    let mut p=Lex::new(dict); p.expect(b"<<")?;
    let mut found=None;
    loop {
        let key=p.next()?;
        if key==b">>" { return Ok(found) }
        if key.len()<2 || key[0]!=b'/' { return Err(BAD) }
        let v=p.value(1)?;
        if name_eq(key,name) {
            if found.is_some() { return Err(BAD) }
            found=Some(v);
        }
    }
}
fn field<'a>(dict: &'a [u8], name:&[u8])->R<&'a [u8]> { dict_get(dict,name)?.ok_or(BAD) }
type Ref=(usize,usize);
fn reference(b:&[u8])->R<Ref>{
    let mut p=Lex::new(b);
    let obj=number(p.next()?)?; let gen=number(p.next()?)?;
    p.expect(b"R")?; p.skip(); if p.at!=b.len() { return Err(BAD) }
    Ok((obj,gen))
}
#[derive(Clone,Copy)]
struct Xref { offset: usize, ceiling:usize, generation: usize, seen: bool }
const NONE:Xref=Xref{offset:0,ceiling:0,generation:0,seen:false};

struct Pdf<'a> { data:&'a [u8], objects:[Xref;MAX_OBJS], root:Ref }
impl<'a> Pdf<'a> {
    fn parse(data:&'a [u8]) -> R<Self> {
        if data.len()>MAX_PDF || !data.starts_with(b"%PDF-") { return Err(BAD) }
        let e=data.iter().rposition(|&x|!white(x)).ok_or(BAD)?+1;
        let body=&data[..e];
        let tail=body.strip_suffix(b"%%EOF").ok_or(BAD)?;
        let start=tail.windows(9).rposition(|w|w==b"startxref").ok_or(BAD)?;
        let mut end=Lex::new(&tail[start+9..]);
        let xref=number(end.next()?)?;
        end.skip();
        if end.at!=end.b.len() || xref<8 || xref>=start {return Err(BAD)}
        let mut objects=[NONE;MAX_OBJS];
        let mut current=xref;
        let mut newest_root=None;
        let mut later_size=MAX_OBJS;
        let mut later_start=body.len();
        // Classic incremental tables only. The newest occurrence of every
        // object ID wins, including free entries; never resurrect a deleted
        // generation from an older revision. /Prev must strictly decrease.
        for revision in 0..8{
            let mut p=Lex::new(&body[current..]);
            if p.expect(b"xref").is_err(){return Err(UNSUPPORTED)}
            let mut local=[false;MAX_OBJS];
            loop{
                let tok=p.next()?;
                if tok==b"trailer"{break}
                let base=number(tok)?;
                let count=number(p.next()?)?;
                if count==0||base.checked_add(count).filter(|&n|n<=MAX_OBJS).is_none(){return Err(BAD)}
                for id in base..base+count{
                    if local[id]{return Err(BAD)}
                    local[id]=true;
                    let off=number(p.next()?)?;
                    let generation=number(p.next()?)?;
                    let status=p.next()?;
                    // Some image-to-PDF producers emit 65536 instead of
                    // 65535 for the permanent free object zero sentinel.
                    // Permit this one inert typo, never a live generation.
                    let generation=if id==0&&status==b"f"&&off==0&&generation==65536{65535}
                        else if generation<=65535{generation}else{return Err(BAD)};
                    let entry=match status{
                        b"n" if id>0&&(8..current).contains(&off)=>Xref{offset:off,ceiling:current,generation,seen:true},
                        b"f"=>Xref{offset:0,ceiling:0,generation,seen:true},
                        _=>return Err(BAD),
                    };
                    if !objects[id].seen{objects[id]=entry;}
                }
            }
            let trailer=p.value(0)?;
            if dict_get(trailer,b"/Encrypt")?.is_some()||dict_get(trailer,b"/XRefStm")?.is_some(){return Err(UNSUPPORTED)}
            let size=number(field(trailer,b"/Size")?)?;
            if size==0||size>later_size||local[size..].iter().any(|&v|v){return Err(BAD)}
            later_size=size;
            if revision==0{newest_root=Some(reference(field(trailer,b"/Root")?)?);}
            // Check this revision's own startxref and EOF delimiters.
            p.expect(b"startxref")?;
            if number(p.next()?)?!=current{return Err(BAD)}
            while p.b.get(p.at).is_some_and(|&c|white(c)){p.at+=1;}
            if p.b.get(p.at..p.at+5)!=Some(b"%%EOF"){return Err(BAD)}
            p.at+=5;
            if current+p.at>later_start||revision==0&&current+p.at!=body.len(){return Err(BAD)}
            later_start=current;
            let prev=dict_get(trailer,b"/Prev")?;
            if let Some(prev)=prev{
                let off=number(prev)?;
                if off<8||off>=current||revision==7{return Err(UNSUPPORTED)}
                current=off;
            }else{
                if !objects[0].seen||objects[0].offset!=0||objects[0].generation!=65535{return Err(BAD)}
                return Ok(Self{data:&data[..xref],objects,root:newest_root.ok_or(BAD)?});
            }
        }
        Err(UNSUPPORTED)
    }
    fn object(&self,(id,gen):Ref)->R<(&'a [u8],Lex<'a>)>{
        let slot=self.objects.get(id).ok_or(BAD)?;
        if !slot.seen || slot.offset==0 || slot.generation!=gen || id==0 {return Err(BAD)}
        let mut p=Lex::new(self.data.get(slot.offset..slot.ceiling).ok_or(BAD)?);
        // No leading whitespace is accepted at the xref offset.
        if white(p.b[0]) || number(p.next()?)?!=id || number(p.next()?)?!=gen {return Err(BAD)}
        p.expect(b"obj")?; let obj=p.value(0)?; Ok((obj,p))
    }
    fn plain(&self,r:Ref)->R<&'a [u8]>{
        let (obj,mut p)=self.object(r)?;p.expect(b"endobj")?;Ok(obj)
    }
    /// Follow and validate the whole ordered page tree. The /Count values
    /// are checked against actual leaves, not trusted to skip subtrees.
    /// The seen bitmap also rejects duplicate leaves and cycles. A malformed
    /// later branch must not make the displayed page count misleading.
    fn walk_pages(
        &self, node:Ref, parent:Option<Ref>, depth:usize, seen:&mut [bool; MAX_OBJS],
        wanted:usize, total:&mut usize, selected:&mut Option<Ref>,
    )->R<()> {
        if depth>=16{return Err(TREE_LIMIT)}
        let seen_slot=seen.get_mut(node.0).ok_or(BAD)?;
        if *seen_slot{return Err(BAD)}
        *seen_slot=true;
        let dict=self.plain(node)?;
        let actual_parent=dict_get(dict,b"/Parent")?.map(reference).transpose()?;
        if actual_parent!=parent{return Err(BAD)}
        match field(dict,b"/Type")? {
            kind if name_eq(kind,b"/Page")=>{
                if parent.is_none() || dict_get(dict,b"/Kids")?.is_some(){return Err(BAD)}
                if *total>=MAX_PAGES{return Err(TREE_LIMIT)}
                if *total==wanted{*selected=Some(node)}
                *total+=1;
            }
            kind if name_eq(kind,b"/Pages")=>{
                let count=number(field(dict,b"/Count")?)?;
                if count>MAX_PAGES{return Err(TREE_LIMIT)}
                let mut kids=Lex::new(field(dict,b"/Kids")?);
                kids.expect(b"[")?;
                let before=*total;
                loop {
                    let mut look=kids;
                    if look.next()?==b"]" {kids=look;break}
                    let child=reference(kids.value(0)?)?;
                    self.walk_pages(child,Some(node),depth+1,seen,wanted,total,selected)?;
                }
                kids.skip();
                if kids.at!=kids.b.len() || *total-before!=count{return Err(BAD)}
            }
            _=>return Err(BAD)
        }
        Ok(())
    }
    fn page(&self,wanted:usize)->R<(&'a[u8],usize)>{
        let root=self.plain(self.root)?;
        if !name_eq(field(root,b"/Type")?,b"/Catalog"){return Err(BAD)}
        let pages=reference(field(root,b"/Pages")?)?;
        let mut seen=[false;MAX_OBJS];
        let mut selected=None;
        let mut total=0;
        self.walk_pages(pages,None,0,&mut seen,wanted,&mut total,&mut selected)?;
        let selected=selected.ok_or(PAGE_RANGE)?;
        Ok((self.plain(selected)?,total))
    }
    fn stream_bytes(&self,r:Ref,limit:usize)->R<(&'a [u8],&'a [u8])>{
        let (dict,mut p)=self.object(r)?;
        let len=field(dict,b"/Length")?;
        let n=if let Ok(n)=number(len) { n } else {number(self.plain(reference(len)?)?)?};
        if n>limit {return Err(LIMIT)}
        p.expect(b"stream")?;
        match p.b.get(p.at..p.at+2) {
            Some(b"\r\n")=>p.at+=2,_ if p.b.get(p.at)==Some(&b'\n')=>p.at+=1,_=>return Err(STREAM)
        }
        let bytes=p.b.get(p.at..p.at+n).ok_or(STREAM)?;
        p.at+=n;p.expect(b"endstream")?;p.expect(b"endobj")?;
        Ok((dict,bytes))
    }
    fn content(&self,r:Ref)->R<(&'a [u8],Filters)>{
        let (dict,bytes)=self.stream_bytes(r,MAX_CONTENT)?;
        let filters=Filters::parse(dict_get(dict,b"/Filter")?)?;
        filters.check_params(dict_get(dict,b"/DecodeParms")?)?;
        Ok((bytes,filters))
    }
    fn resolved(&self,value:&'a [u8])->R<&'a [u8]>{
        if let Ok(r)=reference(value){self.plain(r)}else{Ok(value)}
    }
}

#[derive(Clone,Copy,PartialEq)]
enum Filter{Flate,Ascii85,AsciiHex}
fn filter_name(n:&[u8])->R<Filter>{
    if name_eq(n,b"/FlateDecode"){Ok(Filter::Flate)}
    else if name_eq(n,b"/ASCII85Decode"){Ok(Filter::Ascii85)}
    else if name_eq(n,b"/ASCIIHexDecode"){Ok(Filter::AsciiHex)}
    else{Err(STREAM)}
}
struct Filters{first:Option<Filter>,second:Option<Filter>}
impl Filters{
    fn parse(v:Option<&[u8]>)->R<Self>{
        let mut f=Self{first:None,second:None};
        let Some(v)=v else{return Ok(f)};
        if v==b"null"{return Ok(f)}
        if v.starts_with(b"[") {
            let mut p=Lex::new(v);p.expect(b"[")?;
            let t=p.next()?;
            if t!=b"]"{
                f.first=Some(filter_name(t)?);
                let t=p.next()?;
                if t!=b"]"{
                    f.second=Some(filter_name(t)?);
                    p.expect(b"]")?;
                }
            }
        }else{f.first=Some(filter_name(v)?);}
        // Deliberately accept only the supported order and depth.
        if f.second.is_some() && (f.first==Some(Filter::Flate)||f.second!=Some(Filter::Flate)){
            return Err(STREAM)
        }
        Ok(f)
    }
    fn check_params(&self,v:Option<&[u8]>)->R<()>{
        let Some(v)=v else{return Ok(())};
        if v==b"null"{return Ok(())}
        let count=self.first.is_some() as usize+self.second.is_some() as usize;
        let mut p=Lex::new(v);p.expect(b"[").map_err(|_|STREAM)?;
        for _ in 0..count{p.expect(b"null").map_err(|_|STREAM)?;}
        p.expect(b"]").map_err(|_|STREAM)?;
        Ok(())
    }
    fn decode(&self,input:&[u8],out:&mut[u8])->R<usize>{
        match (self.first,self.second){
            (None,None)=>{out.get_mut(..input.len()).ok_or(LIMIT)?.copy_from_slice(input);Ok(input.len())}
            (Some(Filter::Flate),None)=>zlib_decode(input,out),
            (Some(a @ (Filter::Ascii85|Filter::AsciiHex)),None)=>ascii_decode(a,input,|n,b|{
                *out.get_mut(n).ok_or(LIMIT)?=b;Ok(())
            }),
            (Some(a @ (Filter::Ascii85|Filter::AsciiHex)),Some(Filter::Flate))=>{
                // Use the existing fixed scratch; count/validate the
                // intermediate first, decode into its tail, then inflate
                // into the disjoint prefix. No additional kernel stack buffer.
                let n=ascii_decode(a,input,|_,_|Ok(()))?;
                let split=out.len().checked_sub(n).ok_or(LIMIT)?;
                let (dst,tmp)=out.split_at_mut(split);
                ascii_decode(a,input,|i,b|{tmp[i]=b;Ok(())})?;
                zlib_decode(tmp,dst)
            }
            _=>Err(STREAM)
        }
    }
}
fn ascii_decode(kind:Filter,input:&[u8],mut emit:impl FnMut(usize,u8)->R<()>)->R<usize>{
    let mut n=0usize;
    let mut push=|b|{if n==MAX_CONTENT{return Err(LIMIT)}emit(n,b)?;n+=1;Ok(())};
    let mut chars=input.iter().copied().filter(|&b|!white(b));
    match kind{
        Filter::AsciiHex=>{
            let mut high=None;
            loop{
                let c=chars.next().ok_or(STREAM)?;
                if c==b'>'{if let Some(h)=high{push(h<<4)?}break}
                let d=hex(c).map_err(|_|STREAM)?;
                if let Some(h)=high.take(){push(h<<4|d)?}else{high=Some(d)}
            }
        }
        Filter::Ascii85=>{
            let (mut group,mut digits)=(0u64,0usize);
            loop{
                let c=chars.next().ok_or(STREAM)?;
                if c==b'~'{
                    if chars.next()!=Some(b'>')||digits==1{return Err(STREAM)}
                    if digits!=0{
                        for _ in digits..5{group=group*85+84;}
                        let value=u32::try_from(group).map_err(|_|STREAM)?;
                        for b in &value.to_be_bytes()[..digits-1]{push(*b)?;}
                    }
                    break;
                }
                if c==b'z'{
                    if digits!=0{return Err(STREAM)}
                    for _ in 0..4{push(0)?;}
                    continue;
                }
                if !(b'!'..=b'u').contains(&c){return Err(STREAM)}
                group=group*85+(c-b'!') as u64;digits+=1;
                if digits==5{
                    let value=u32::try_from(group).map_err(|_|STREAM)?;
                    for b in value.to_be_bytes(){push(b)?;}
                    group=0;digits=0;
                }
            }
        }
        _=>return Err(STREAM)
    }
    if chars.next().is_some(){return Err(STREAM)}
    Ok(n)
}

fn zlib_decode(input:&[u8],out:&mut [u8])->R<usize>{
    if input.len()<6 || input[0]&15!=8 || input[0]>>4>7
        || (u16::from_be_bytes([input[0],input[1]]))%31!=0 || input[1]&32!=0 {return Err(STREAM)}
    let n=browser::inflate_raw(&input[2..input.len()-4],out).map_err(|_|STREAM)?;
    let (mut a,mut b)=(1u32,0u32);
    for &v in &out[..n]{a=(a+v as u32)%65521;b=(b+a)%65521;}
    let got=u32::from_be_bytes(input[input.len()-4..].try_into().map_err(|_|STREAM)?);
    if got!=(b<<16|a){return Err(STREAM)}
    Ok(n)
}
struct Text<'a>{out:&'a mut[u8],len:usize}
impl<'a> Text<'a>{
    fn emit(&mut self,c:u8)->R<()> {
        if self.len>=self.out.len(){return Err(LIMIT)}
        self.out[self.len]=if matches!(c,b'\n'|32..=126){c}else{b'?'};
        self.len+=1;Ok(())
    }
    fn line(&mut self)->R<()> {if self.len>0 && self.out[self.len-1]!=b'\n'{self.emit(b'\n')?} Ok(())}
    fn string(&mut self,tok:&[u8])->R<()> {
        let b=tok.get(1..tok.len().checked_sub(1).ok_or(BAD)?).ok_or(BAD)?;
        if tok[0]==b'<'{
            let mut high=None;
            for &c in b{
                if white(c){continue}
                let d=hex(c)?;
                if let Some(h)=high.take(){self.emit(h<<4|d)?}else{high=Some(d)}
            }
            if let Some(h)=high{self.emit(h<<4)?}
            return Ok(())
        }
        if tok[0]!=b'(' { return Err(BAD) }
        let mut i=0;
        while i<b.len(){
            let c=b[i];i+=1;
            if c!=b'\\' {self.emit(if c==b'\r'{b'\n'}else{c})?;continue}
            let d=*b.get(i).ok_or(BAD)?;i+=1;
            match d{
                b'n'=>self.emit(b'\n')?,b'r'=>self.emit(b'\n')?,b't'|b'b'|b'f'=>self.emit(b' ')?,
                b'\n'=>{},b'\r'=>{if b.get(i)==Some(&b'\n'){i+=1}},
                b'0'..=b'7'=>{
                    let mut v=(d-b'0') as u16;
                    for _ in 0..2{
                        if let Some(&x @ b'0'..=b'7')=b.get(i){v=v*8+(x-b'0') as u16;i+=1;}else{break}
                    }
                    self.emit(v as u8)?
                }
                _=>self.emit(d)?
            }
        }
        Ok(())
    }
    fn array(&mut self,arr:&[u8])->R<()>{
        let mut p=Lex::new(arr);p.expect(b"[")?;
        loop{
            let t=p.next()?;
            if t==b"]"{return Ok(())}
            if t.starts_with(b"(")||(t.starts_with(b"<")&&!t.starts_with(b"<<")){self.string(t)?}
            else if !t.iter().all(|&c|c.is_ascii_digit()||b"+-.".contains(&c)){return Err(STREAM)}
        }
    }
    fn stream(&mut self,data:&[u8])->R<()>{
        let mut p=Lex::new(data);
        let mut last=&b""[..];let mut in_text=false;
        loop{
            p.skip();if p.at==p.b.len(){break}
            let before=p;
            let t=p.next()?;
            match t{
                b"BI"=>return Err(STREAM), // inline image has its own binary lexer
                b"BT"=>{if in_text{return Err(STREAM)}in_text=true;last=b""}
                b"ET"=>{if !in_text{return Err(STREAM)}in_text=false;self.line()?;last=b""}
                b"Tj"|b"'"|b"\"" if in_text=>{
                    if t!=b"Tj"{self.line()?}
                    self.string(last)?;self.line()?;last=b"";
                }
                b"TJ" if in_text=>{
                    self.array(last)?;self.line()?;last=b"";
                }
                b"["|b"<<"=>{
                    p=before;last=p.value(0)?;
                }
                _=>last=t,
            }
        }
        if in_text{return Err(STREAM)}
        Ok(())
    }
}

/// The page tree was verified even if the chosen page's content cannot be
/// interpreted. Return its count separately so a blank, scanned or malformed
/// content stream on one page does not prevent navigation to another page.
pub struct PagePreview {
    pub count:usize,
    pub text_len:R<usize>,
}
/// The page index is zero-based. Only text_len=Ok(_) permits showing output.
/// A top-level failure means the ordered page tree itself is unsupported or
/// damaged; never show an invented page count.
pub fn page_text(data:&[u8],page_index:usize,scratch:&mut [u8],out:&mut [u8])->R<PagePreview>{
    if scratch.len()<MAX_CONTENT{return Err(LIMIT)}
    let pdf=Pdf::parse(data)?;
    let (page,count)=pdf.page(page_index)?;
    let text_len=page_content(&pdf,page,&mut scratch[..MAX_CONTENT],out);
    Ok(PagePreview{count,text_len})
}
fn read_page_contents(pdf:&Pdf<'_>,page:&[u8],scratch:&mut [u8])->R<usize>{
    let Some(contents)=dict_get(page,b"/Contents")? else{return Ok(0)};
    let mut total=0usize;
    // Concatenate all bounded streams before lexing, as one page content
    // program. BT/ET, graphics state and operands may span adjacent streams.
    let mut extract=|r|->R<()> {
        let (stream,filters)=pdf.content(r)?;
        if total>0{
            *scratch.get_mut(total).ok_or(LIMIT)?=b'\n';
            total+=1;
        }
        let dst=&mut scratch[total..];
        let n=filters.decode(stream,dst)?;
        total+=n;
        Ok(())
    };
    let contents=if contents.starts_with(b"["){contents}else{
        let r=reference(contents)?;
        let (obj,mut rest)=pdf.object(r)?;
        if obj.starts_with(b"["){rest.expect(b"endobj")?;obj}else{contents}
    };
    if contents.starts_with(b"["){
        let mut p=Lex::new(contents);p.expect(b"[")?;
        let mut streams=0;
        loop{
            let mut peek=p;
            if peek.next()?==b"]"{break}
            if streams==16{return Err(LIMIT)}
            extract(reference(p.value(0)?)?)?;
            streams+=1;
        }
    } else {extract(reference(contents)?)?;}
    Ok(total)
}
fn page_content(pdf:&Pdf<'_>,page:&[u8],scratch:&mut [u8],out:&mut[u8])->R<usize>{
    let total=read_page_contents(pdf,page,scratch)?;
    let mut text=Text{out,len:0};
    text.stream(&scratch[..total])?;
    Ok(text.len)
}

/// Preserve the host-level first-page API for previous regression tests.
#[allow(dead_code)]
pub fn first_page_text(data:&[u8],scratch:&mut[u8],out:&mut[u8])->R<usize>{
    page_text(data,0,scratch,out)?.text_len
}

const IMAGE_UNSUPPORTED:&str="PDF preview: not a supported full-page baseline JPEG.";
/// The returned bytes are borrowed directly from the already validated
/// document snapshot; they are not a decoded picture. The caller still
/// must invoke a checked JPEG decoder before displaying pixels.
pub struct JpegPage<'a>{
    pub count:usize,
    pub image:R<JpegImage<'a>>,
}
pub struct JpegImage<'a>{
    pub bytes:&'a [u8],
    pub width:usize,
    pub height:usize,
}
/// Only the strictly bounded common scanned-page case is recognized:
/// one q cm /Name Do Q covering a positive origin MediaBox. No crop,
/// rotation, annotation, mask, alpha, custom Decode or competing drawing.
pub fn page_jpeg<'a>(data:&'a [u8],page_index:usize,scratch:&mut[u8])->R<JpegPage<'a>>{
    if scratch.len()<MAX_CONTENT{return Err(LIMIT)}
    let pdf=Pdf::parse(data)?;
    let (page,count)=pdf.page(page_index)?;
    Ok(JpegPage{count,image:jpeg_image(&pdf,page,&mut scratch[..MAX_CONTENT])})
}
/// Exact fixed point decimal in millionths: PDF real syntax, bounded
/// coordinate range, no floating-point equality/rounding surprises.
fn coord(b:&[u8])->R<i64>{
    let (negative,b)=if let Some(x)=b.strip_prefix(b"-"){(true,x)}
        else if let Some(x)=b.strip_prefix(b"+"){(false,x)}else{(false,b)};
    let mut whole=0i64;let mut fraction=0i64;let mut n=0usize;
    let mut point=false;let mut digit=false;
    for &c in b{
        if c==b'.'&&!point{point=true;continue}
        if !c.is_ascii_digit(){return Err(IMAGE_UNSUPPORTED)}
        digit=true;
        let d=(c-b'0') as i64;
        if point{
            if n<6{fraction=fraction*10+d;n+=1;}
            else if d!=0{return Err(IMAGE_UNSUPPORTED)}
        }else{
            whole=whole.checked_mul(10).and_then(|x|x.checked_add(d)).ok_or(IMAGE_UNSUPPORTED)?;
            if whole>100_000{return Err(IMAGE_UNSUPPORTED)}
        }
    }
    if !digit{return Err(IMAGE_UNSUPPORTED)}
    for _ in n..6{fraction*=10;}
    let v=whole*1_000_000+fraction;
    Ok(if negative{-v}else{v})
}
fn box_dims(b:&[u8])->R<[i64;4]>{
    let mut p=Lex::new(b);
    p.expect(b"[")?;
    let mut dims=[0;4];
    for d in &mut dims{*d=coord(p.next()?)?;}
    p.expect(b"]")?;p.skip();
    if p.at!=b.len(){return Err(IMAGE_UNSUPPORTED)}
    Ok(dims)
}
fn jpeg_image<'a>(pdf:&Pdf<'a>,page:&'a [u8],scratch:&mut[u8])->R<JpegImage<'a>>{
    // The document's verified parent chain is bounded. Refuse inherited
    // display transforms rather than silently render the wrong page.
    let media=box_dims(pdf.resolved(field(page,b"/MediaBox")?)?)?;
    if media[0]!=0||media[1]!=0||media[2]<=0||media[3]<=0{return Err(IMAGE_UNSUPPORTED)}
    let mut node=page;
    for level in 0..16{
        for key in [b"/Group".as_slice(),b"/Annots",b"/UserUnit",b"/OC"]{
            if dict_get(node,key)?.is_some(){return Err(IMAGE_UNSUPPORTED)}
        }
        if let Some(v)=dict_get(node,b"/Rotate")?{
            if coord(pdf.resolved(v)?)?!=0{return Err(IMAGE_UNSUPPORTED)}
        }
        if let Some(v)=dict_get(node,b"/CropBox")?{
            if box_dims(pdf.resolved(v)?)?!=media{return Err(IMAGE_UNSUPPORTED)}
        }
        let Some(parent)=dict_get(node,b"/Parent")? else{break};
        if level==15{return Err(TREE_LIMIT)}
        node=pdf.plain(reference(parent)?)?;
    }
    let total=read_page_contents(pdf,page,scratch)?;
    let mut p=Lex::new(&scratch[..total]);
    p.expect(b"q").map_err(|_|IMAGE_UNSUPPORTED)?;
    let mut matrix=[0i64;6];for d in &mut matrix{*d=coord(p.next()?)?;}
    if matrix!=[media[2],0,0,media[3],0,0]{return Err(IMAGE_UNSUPPORTED)}
    p.expect(b"cm")?;
    let name=p.next()?;
    if name.first()!=Some(&b'/')||name.len()<2{return Err(IMAGE_UNSUPPORTED)}
    p.expect(b"Do")?;p.expect(b"Q")?;p.skip();
    if p.at!=total{return Err(IMAGE_UNSUPPORTED)}
    let resources=pdf.resolved(field(page,b"/Resources")?)?;
    let xobjects=pdf.resolved(field(resources,b"/XObject")?)?;
    let r=reference(field(xobjects,name)?)?;
    let (dict,bytes)=pdf.stream_bytes(r,MAX_JPEG_BYTES)?;
    if !name_eq(field(dict,b"/Type")?,b"/XObject")
        ||!name_eq(field(dict,b"/Subtype")?,b"/Image")
        ||!name_eq(field(dict,b"/Filter")?,b"/DCTDecode")
        ||number(field(dict,b"/BitsPerComponent")?)?!=8{return Err(IMAGE_UNSUPPORTED)}
    for key in [b"/Mask".as_slice(),b"/SMask",b"/SMaskInData",b"/ImageMask",b"/Decode",b"/OC",b"/Alternates"]{
        if dict_get(dict,key)?.is_some(){return Err(IMAGE_UNSUPPORTED)}
    }
    if dict_get(dict,b"/DecodeParms")?.is_some_and(|v|v!=b"null"){return Err(IMAGE_UNSUPPORTED)}
    let color=field(dict,b"/ColorSpace")?;
    let components=if name_eq(color,b"/DeviceRGB"){3}
        else if name_eq(color,b"/DeviceGray"){1}else{return Err(IMAGE_UNSUPPORTED)};
    let width=number(field(dict,b"/Width")?)?;
    let height=number(field(dict,b"/Height")?)?;
    if !(1..=4096).contains(&width)||!(1..=4096).contains(&height)
        ||width.checked_mul(height).filter(|&v|v<=MAX_JPEG_PIXELS).is_none(){return Err(LIMIT)}
    jpeg_header(bytes,width,height,components)?;
    Ok(JpegImage{bytes,width,height})
}
/// Validate actual SOF0 dimensions/components against the PDF stream
/// declarations, and require a bounded baseline JPEG. The full decoder
/// remains responsible for validation of entropy, tables and pixels.
fn jpeg_header(bytes:&[u8],width:usize,height:usize,components:usize)->R<()>{
    if !bytes.starts_with(&[0xff,0xd8])||!bytes.ends_with(&[0xff,0xd9]){return Err(IMAGE_UNSUPPORTED)}
    let mut at=2;let mut found=false;
    while at<bytes.len(){
        if bytes.get(at)!=Some(&0xff){return Err(IMAGE_UNSUPPORTED)}
        while bytes.get(at)==Some(&0xff){at+=1;}
        let marker=*bytes.get(at).ok_or(IMAGE_UNSUPPORTED)?;at+=1;
        if marker==0||marker==0xd8||marker==0xd9||marker==1||(0xd0..=0xd7).contains(&marker){
            return Err(IMAGE_UNSUPPORTED)
        }
        let len=u16::from_be_bytes(bytes.get(at..at+2).ok_or(IMAGE_UNSUPPORTED)?.try_into().map_err(|_|IMAGE_UNSUPPORTED)?) as usize;
        if len<2{return Err(IMAGE_UNSUPPORTED)}
        let end=at.checked_add(len).ok_or(IMAGE_UNSUPPORTED)?;
        let d=bytes.get(at+2..end).ok_or(IMAGE_UNSUPPORTED)?;
        if marker==0xc0{
            if found||d.len()!=6+components*3||d[0]!=8||d[5] as usize!=components
                ||u16::from_be_bytes([d[1],d[2]]) as usize!=height
                ||u16::from_be_bytes([d[3],d[4]]) as usize!=width{return Err(IMAGE_UNSUPPORTED)}
            found=true;
        }else if (0xc1..=0xcf).contains(&marker)&&marker!=0xc4{
            return Err(IMAGE_UNSUPPORTED)
        }else if marker==0xda{
            if !found||d.first().copied()!=Some(components as u8)||end>=bytes.len()-2{return Err(IMAGE_UNSUPPORTED)}
            return Ok(())
        }
        at=end;
    }
    Err(IMAGE_UNSUPPORTED)
}

/// Bounded vector-only page renderer. Unlike the text preview, this repaints
/// actual PDF coordinates, colors and winding. Never advertise a partly
/// rendered page: every content operator must belong to the supported subset.
#[path="pdf_vector.rs"]
mod vector;
pub use vector::page_vector;
