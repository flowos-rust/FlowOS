// Render the actual same egui layout using a CPU rasterizer. Used only in
// display-less test environments; not a concept/mockup.
use super::*;
use egui::{Color32, Pos2, Rect, TextureId};
use std::collections::HashMap;
struct Tex{w:usize,h:usize,p:Vec<Color32>}
fn edge(a:Pos2,b:Pos2,p:Pos2)->f32{(b.x-a.x)*(p.y-a.y)-(b.y-a.y)*(p.x-a.x)}
pub fn save(app:&mut App,path:&Path)->Res<()>{
 const W:usize=850;const H:usize=570;
 let ctx=egui::Context::default();
 set_theme(&ctx);
 let mut tex=HashMap::<TextureId,Tex>::new();
 let mut prim=Vec::new();
 for _ in 0..3 {
  let raw=egui::RawInput{screen_rect:Some(Rect::from_min_size(Pos2::ZERO,egui::vec2(W as f32,H as f32))),..Default::default()};
  let out=ctx.run(raw,|c|app.draw(c));
  for(id,delta)in out.textures_delta.set{
   let [w,h]=delta.image.size();let p=match delta.image{egui::ImageData::Color(im)=>im.pixels.clone(),egui::ImageData::Font(im)=>im.srgba_pixels(None).collect()};
   if let Some([x,y])=delta.pos{if let Some(t)=tex.get_mut(&id){for yy in 0..h{for xx in 0..w{t.p[(y+yy)*t.w+x+xx]=p[yy*w+xx]}}}}
   else{tex.insert(id,Tex{w,h,p});}
  }
  prim=ctx.tessellate(out.shapes,out.pixels_per_point);
 }
 let mut canvas=vec![[15u8,25,42,255];W*H];
 for cp in prim{
  let egui::epaint::Primitive::Mesh(m)=cp.primitive else{continue};
  let Some(t)=tex.get(&m.texture_id)else{continue};
  for tri in m.indices.chunks_exact(3){
   let a=&m.vertices[tri[0]as usize];let b=&m.vertices[tri[1]as usize];let c=&m.vertices[tri[2]as usize];
   let d=edge(a.pos,b.pos,c.pos);if d.abs()<1e-6{continue}
   let x0=(a.pos.x.min(b.pos.x).min(c.pos.x).floor().max(cp.clip_rect.min.x).max(0.))as usize;
   let y0=(a.pos.y.min(b.pos.y).min(c.pos.y).floor().max(cp.clip_rect.min.y).max(0.))as usize;
   let x1=(a.pos.x.max(b.pos.x).max(c.pos.x).ceil().min(cp.clip_rect.max.x).min(W as f32))as usize;
   let y1=(a.pos.y.max(b.pos.y).max(c.pos.y).ceil().min(cp.clip_rect.max.y).min(H as f32))as usize;
   for y in y0..y1{for x in x0..x1{
    let p=Pos2::new(x as f32+0.5,y as f32+0.5);let wa=edge(b.pos,c.pos,p)/d;let wb=edge(c.pos,a.pos,p)/d;let wc=1.-wa-wb;if wa<0.||wb<0.||wc<0.{continue}
    let u=(a.uv.x*wa+b.uv.x*wb+c.uv.x*wc)*t.w as f32-0.5;let v=(a.uv.y*wa+b.uv.y*wb+c.uv.y*wc)*t.h as f32-0.5;
    let tx=u.round().clamp(0.,(t.w-1)as f32)as usize;let ty=v.round().clamp(0.,(t.h-1)as f32)as usize;
    let tt=t.p[ty*t.w+tx].to_array();let ca=a.color.to_array();let cb=b.color.to_array();let cc=c.color.to_array();
    let col=std::array::from_fn::<f32,4,_>(|i|((ca[i]as f32*wa+cb[i]as f32*wb+cc[i]as f32*wc)/255.)*tt[i]as f32);
    let dst=&mut canvas[y*W+x];let al=col[3]/255.;for i in 0..3{dst[i]=(col[i]+dst[i]as f32*(1.-al)).clamp(0.,255.)as u8;}dst[3]=255;
   }}
  }
 }
 let raw:Vec<u8>=canvas.into_iter().flatten().collect();
 image::save_buffer(path,&raw,W as u32,H as u32,image::ColorType::Rgba8)?;
 Ok(())
}
