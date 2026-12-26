"""Independent synthetic PDF vector fixtures; no private documents."""
from pathlib import Path
from reportlab.pdfgen.canvas import Canvas

COLORS = ((220, 30, 40), (20, 140, 210), (65, 170, 70), (130, 60, 180))
def make_vector_pdf(target:Path):
    pdf=Canvas(str(target),pagesize=(240,240),pageCompression=1)
    def color(idx):
        pdf.setFillColorRGB(*(v/255 for v in COLORS[idx]))
    # rectangles, multiple subpaths (even-odd cutout), straight polygon,
    # negative-width rectangle and nested transformation/save/restore.
    for first,second in [(0,1),(2,3)]:
        color(first)
        pdf.rect(10,140,100,90,fill=1,stroke=0)
        path=pdf.beginPath()
        path.rect(130,140,100,90)
        path.rect(155,165,50,40)
        pdf.drawPath(path,fill=1,stroke=0,fillMode=0)
        color(second)
        pdf.saveState();pdf.translate(120,70);pdf.rotate(90)
        tri=pdf.beginPath();tri.moveTo(0,0);tri.lineTo(55,25);tri.lineTo(0,80);tri.close()
        pdf.drawPath(tri,fill=1,stroke=0)
        pdf.restoreState()
        pdf.rect(230,10,-100,100,fill=1,stroke=0)
        # gray, nonzero winding uses same orientation for inner and outer.
        pdf.setFillGray(.65)
        path=pdf.beginPath();path.rect(15,10,50,45);path.rect(25,20,30,25)
        pdf.drawPath(path,fill=1,stroke=0,fillMode=1)
        pdf.showPage()
    pdf.save()
    assert b"/ASCII85Decode /FlateDecode" in target.read_bytes()

def make_curves_pdf(target:Path):
    pdf=Canvas(str(target),pagesize=(240,240),pageCompression=1)
    def color(idx):
        pdf.setFillColorRGB(*(v/255 for v in COLORS[idx]))
    # Independently generated genuine cubic curves (circle, compound ellipse
    # even-odd cutout, and affine transformed closed curve). Keep lower
    # rectangle as an orientation/straight-edge control for guest pixels.
    for first,second in [(0,1),(2,3)]:
        color(first)
        pdf.ellipse(10,130,110,230,fill=1,stroke=0)
        path=pdf.beginPath()
        path.ellipse(130,130,100,100)
        path.ellipse(155,155,50,50)
        pdf.drawPath(path,fill=1,stroke=0,fillMode=0)
        color(second)
        pdf.saveState();pdf.translate(120,70);pdf.rotate(90)
        curved=pdf.beginPath();curved.moveTo(0,0)
        curved.curveTo(65,-10,60,25,0,80)
        curved.curveTo(12,40,-8,15,0,0)
        curved.close()
        pdf.drawPath(curved,fill=1,stroke=0)
        pdf.restoreState()
        pdf.rect(230,10,-100,100,fill=1,stroke=0)
        pdf.setFillGray(.65)
        path=pdf.beginPath();path.rect(15,10,50,45);path.rect(25,20,30,25)
        pdf.drawPath(path,fill=1,stroke=0,fillMode=1)
        pdf.showPage()
    pdf.save()
    assert b"/ASCII85Decode /FlateDecode" in target.read_bytes()
