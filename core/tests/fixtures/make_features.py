"""Builds features.docx: headers/footers with page fields, footnotes, endnotes,
comments, tracked changes, a text box, a floating picture and an EMF picture.
Run: python3 make_features.py  (writes features.docx next to this script)."""
import os, struct, zipfile, zlib

HERE = os.path.dirname(os.path.abspath(__file__))
W = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:v="urn:schemas-microsoft-com:vml"'
HDR = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'

def png(w, h, rgb):
    raw = b''.join(b'\x00' + bytes(rgb) * w for _ in range(h))
    c = lambda t, d: struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t + d) & 0xffffffff)
    return b'\x89PNG\r\n\x1a\n' + c(b'IHDR', struct.pack('>IIBBBBB', w, h, 8, 2, 0, 0, 0)) + c(b'IDAT', zlib.compress(raw)) + c(b'IEND', b'')

def emf():
    # EMR_HEADER + EMR_RECTANGLE + EMR_EOF: a 200x100 logical-unit rectangle.
    bounds = struct.pack('<4i', 0, 0, 200, 100)
    frame = struct.pack('<4i', 0, 0, 5292, 2646)  # 0.01 mm
    recs = [struct.pack('<II', 43, 24) + struct.pack('<4i', 10, 10, 190, 90),  # EMR_RECTANGLE
            struct.pack('<IIIII', 14, 20, 0, 0, 20)]                             # EMR_EOF
    body = b''.join(recs)
    size = 108 + len(body)
    header = struct.pack('<II', 1, 108) + bounds + frame + struct.pack('<IIIIHHIII', 0x464D4520, 0x10000, size, 3, 0, 0, 0, 0, 0) \
        + struct.pack('<ii', 1920, 1080) + struct.pack('<ii', 508, 286) + struct.pack('<III', 0, 0, 0) + struct.pack('<ii', 508000, 285750)
    return header + body

def run(text, rpr=''):
    return f'<w:r>{"<w:rPr>"+rpr+"</w:rPr>" if rpr else ""}<w:t xml:space="preserve">{text}</w:t></w:r>'

def p(inner, ppr=''):
    return f'<w:p>{"<w:pPr>"+ppr+"</w:pPr>" if ppr else ""}{inner}</w:p>'

def drawing_inline(rid, cx, cy, did):
    return (f'<w:r><w:drawing><wp:inline><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="{did}" name="Pic{did}"/>'
            f'<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic>'
            f'<pic:nvPicPr><pic:cNvPr id="{did}" name="p"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rid}"/></pic:blipFill>'
            f'<pic:spPr><a:prstGeom prst="rect"/></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>')

def drawing_anchor(rid, cx, cy, did):
    return (f'<w:r><w:drawing><wp:anchor distT="0" distB="0" distL="114300" distR="114300" simplePos="0" relativeHeight="1" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">'
            f'<wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="column"><wp:align>right</wp:align></wp:positionH>'
            f'<wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>'
            f'<wp:extent cx="{cx}" cy="{cy}"/><wp:wrapSquare wrapText="bothSides"/><wp:docPr id="{did}" name="Float{did}"/>'
            f'<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic>'
            f'<pic:nvPicPr><pic:cNvPr id="{did}" name="f"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rid}"/></pic:blipFill>'
            f'<pic:spPr><a:prstGeom prst="rect"/></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>')

TEXTBOX = ('<w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor distT="0" distB="0" distL="114300" distR="114300" simplePos="0" relativeHeight="2" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">'
           '<wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>'
           '<wp:extent cx="2286000" cy="457200"/><wp:wrapSquare wrapText="bothSides"/><wp:docPr id="20" name="Text Box 1"/>'
           '<a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:prstGeom prst="rect"/></wps:spPr>'
           '<wps:txbx><w:txbxContent>' + p(run('Text inside a text box')) + '</w:txbxContent></wps:txbx><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice>'
           '<mc:Fallback><w:pict><v:shape style="width:180pt;height:36pt"><v:textbox><w:txbxContent>' + p(run('Text inside a text box')) + '</w:txbxContent></v:textbox></v:shape></w:pict></mc:Fallback></mc:AlternateContent></w:r>')

page_field = ('<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r>'
              '<w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>')

long_para = ' '.join(['Long paragraph sentence number %d keeps going so that it wraps onto many lines.' % i for i in range(70)])
table_rows = ''.join(f'<w:tr><w:tc><w:tcPr><w:tcW w:w="4680" w:type="dxa"/></w:tcPr>{p(run(f"Row {i}"))}</w:tc><w:tc><w:tcPr><w:tcW w:w="4680" w:type="dxa"/></w:tcPr>{p(run("Value %d" % i))}</w:tc></w:tr>' for i in range(60))

body = ''.join([
    p(run('Features test'), '<w:pStyle w:val="Heading1"/>'),
    p(run('A footnote follows')
      + '<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r>'
      + run(' and an endnote') + '<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:endnoteReference w:id="1"/></w:r>' + run('.')),
    p(run('Some ') + '<w:commentRangeStart w:id="0"/>' + run('commented text') + '<w:commentRangeEnd w:id="0"/>'
      + '<w:r><w:commentReference w:id="0"/></w:r>' + run(' here.')),
    p(run('Tracked: ') + '<w:ins w:id="5" w:author="Alice" w:date="2026-12-01T10:00:00Z">' + run('inserted words') + '</w:ins>'
      + run(' and ') + '<w:del w:id="6" w:author="Bob" w:date="2026-12-01T11:00:00Z"><w:r><w:delText xml:space="preserve">deleted words</w:delText></w:r></w:del>' + run('.')),
    p(run('Paragraph with a text box:') + TEXTBOX),
    p(drawing_anchor('rIdImg', 952500, 476250, 30) + run('This paragraph wraps around a floating picture on the right. ' * 4)),
    p(run('An EMF picture: ') + drawing_inline('rIdEmf', 1905000, 952500, 31)),
    p(run(long_para)),
    f'<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/></w:tblPr><w:tblGrid><w:gridCol w:w="4680"/><w:gridCol w:w="4680"/></w:tblGrid>{table_rows}</w:tbl>',
    p(run('End of document.')),
    '<w:sectPr><w:headerReference w:type="default" r:id="rIdH1"/><w:headerReference w:type="first" r:id="rIdH2"/>'
    '<w:footerReference w:type="default" r:id="rIdF1"/><w:pgSz w:w="12240" w:h="15840"/>'
    '<w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/><w:titlePg/></w:sectPr>',
])

files = {
    '[Content_Types].xml': HDR + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="emf" ContentType="image/x-emf"/>'
        '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
        '<Override PartName="/word/footnotes.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml"/>'
        '<Override PartName="/word/endnotes.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.endnotes+xml"/>'
        '<Override PartName="/word/comments.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml"/>'
        '<Override PartName="/word/header1.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"/>'
        '<Override PartName="/word/header2.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"/>'
        '<Override PartName="/word/footer1.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml"/></Types>',
    '_rels/.rels': HDR + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>',
    'word/_rels/document.xml.rels': HDR + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rIdFn" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes" Target="footnotes.xml"/>'
        '<Relationship Id="rIdEn" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/endnotes" Target="endnotes.xml"/>'
        '<Relationship Id="rIdCm" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="comments.xml"/>'
        '<Relationship Id="rIdH1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/>'
        '<Relationship Id="rIdH2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header2.xml"/>'
        '<Relationship Id="rIdF1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer" Target="footer1.xml"/>'
        '<Relationship Id="rIdImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/float.png"/>'
        '<Relationship Id="rIdEmf" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/chart.emf"/></Relationships>',
    'word/_rels/header1.xml.rels': HDR + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdLogo" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/logo.png"/></Relationships>',
    'word/document.xml': HDR + f'<w:document {W}><w:body>{body}</w:body></w:document>',
    'word/header1.xml': HDR + f'<w:hdr {W}>' + p(drawing_inline('rIdLogo', 190500, 190500, 40) + run(' ACME Report — page ') + page_field, '<w:jc w:val="right"/>') + '</w:hdr>',
    'word/header2.xml': HDR + f'<w:hdr {W}>' + p(run('First page header'), '<w:jc w:val="center"/>') + '</w:hdr>',
    'word/footer1.xml': HDR + f'<w:ftr {W}>' + p(run('Page ') + page_field + run(' of ') + '<w:fldSimple w:instr=" NUMPAGES "><w:r><w:t>9</w:t></w:r></w:fldSimple>', '<w:jc w:val="center"/>') + '</w:ftr>',
    'word/footnotes.xml': HDR + f'<w:footnotes {W}><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>'
        '<w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>'
        '<w:footnote w:id="1"><w:p><w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r>' + run(' The footnote text.') + '</w:p></w:footnote></w:footnotes>',
    'word/endnotes.xml': HDR + f'<w:endnotes {W}><w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>'
        '<w:endnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:endnote>'
        '<w:endnote w:id="1"><w:p><w:r><w:endnoteRef/></w:r>' + run(' The endnote text.') + '</w:p></w:endnote></w:endnotes>',
    'word/comments.xml': HDR + f'<w:comments {W}><w:comment w:id="0" w:author="Carol" w:date="2026-12-02T09:00:00Z" w:initials="C">'
        + p('<w:r><w:annotationRef/></w:r>' + run('Please double-check this.')) + '</w:comment></w:comments>',
}
with zipfile.ZipFile(os.path.join(HERE, 'features.docx'), 'w', zipfile.ZIP_DEFLATED) as z:
    for name, data in files.items():
        z.writestr(name, data)
    z.writestr('word/media/float.png', png(100, 50, (200, 80, 40)))
    z.writestr('word/media/logo.png', png(20, 20, (40, 90, 200)))
    z.writestr('word/media/chart.emf', emf())
print('wrote features.docx')
