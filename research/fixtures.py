"""Deterministic synthetic OPC fixtures; no Office/Python DOCX library required."""
from pathlib import Path
from zipfile import ZipFile, ZIP_DEFLATED
import base64

ROOT = Path(__file__).resolve().parent
W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
REL = "http://schemas.openxmlformats.org/package/2006/relationships"
CT = "http://schemas.openxmlformats.org/package/2006/content-types"
PNG = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=")

def p(text, props="", runs=None):
    return f'<w:p>{props}{runs if runs is not None else f"<w:r><w:t>{text}</w:t></w:r>"}</w:p>'

heading = p("Heading One", '<w:pPr><w:pStyle w:val="Heading1"/></w:pPr>') + p("Heading Two", '<w:pPr><w:pStyle w:val="Heading2"/></w:pPr>')
table = '<w:tbl><w:tblPr><w:tblW w:w="5000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="2500"/><w:gridCol w:w="2500"/></w:tblGrid><w:tr>' + ''.join('<w:tc><w:tcPr><w:tcW w:w="2500" w:type="dxa"/></w:tcPr>'+p(x)+'</w:tc>' for x in ["CELL-A","CELL-B"]) + '</w:tr></w:tbl>'
image = '''<w:p><w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="1" name="Sentinel image"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="0" name="pixel.png"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImage"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>'''
complex_p = p("", '<w:pPr><w:spacing w:before="100" w:after="200"/><w:keepNext/></w:pPr>', '<w:r><w:rPr><w:b/><w:color w:val="AA0000"/><w:rFonts w:ascii="Arial"/></w:rPr><w:t>UNTOUCHED-BOLD</w:t></w:r><w:r><w:rPr><w:i/><w:sz w:val="28"/></w:rPr><w:t>UNTOUCHED-ITALIC</w:t></w:r>')
cross = p("", runs='<w:r><w:rPr><w:b/></w:rPr><w:t>pre TA</w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t>RGET post</w:t></w:r>')
unknown = '<x:sentinel x:keep="yes"><x:opaque>OPAQUE-CONTENT</x:opaque></x:sentinel>'
cases = {
    "plain": p("TARGET") + p("UNTOUCHED"),
    "headings": p("TARGET") + heading,
    "table": p("TARGET") + table,
    "image": p("TARGET") + image,
    "header_footer": p("TARGET") + p("UNTOUCHED"),
    "complex_styles": p("TARGET") + complex_p,
    "cross_run": cross + complex_p,
    "unknown_xml": p("TARGET") + unknown + p("UNTOUCHED"),
    "tab_boundary": p("", runs='<w:r><w:t>TA</w:t><w:tab/><w:t>RGET</w:t></w:r>'),
    "field_boundary": p("", runs='<w:r><w:t>TA</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>RGET</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>'),
    "alternate_prefix": p("TARGET") + p("UNTOUCHED"),
    "combined": p("TARGET") + heading + table + image + complex_p + unknown,
    "id_plain": p("TARGET") + p("UNTOUCHED"),
    "id_cross_run": cross + complex_p,
}

def fixture(name, content):
    hf = name in ("header_footer", "combined")
    parts = {}
    overrides = [('/word/document.xml','application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml'),('/word/styles.xml','application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml'),('/docProps/core.xml','application/vnd.openxmlformats-package.core-properties+xml')]
    refs = '<w:headerReference w:type="default" r:id="rIdHeader"/><w:footerReference w:type="default" r:id="rIdFooter"/>' if hf else ''
    ns = f'xmlns:w="{W}" xmlns:r="{R}" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:x="urn:word-probe" mc:Ignorable="x"'
    document = f'<w:document {ns}><w:body>{content}<w:sectPr>{refs}<w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>'
    if name.startswith('id_'):
        import re
        document = document.replace('<w:document ', '<w:document xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" ')
        ids = iter(range(1, 1000))
        document = re.sub(r'<w:p>', lambda _: f'<w:p w14:paraId="{next(ids):08X}">', document)
    if name == 'alternate_prefix':
        document = document.replace('xmlns:w=', 'xmlns:v=').replace('<w:', '<v:').replace('</w:', '</v:').replace(' w:', ' v:')
    parts['word/document.xml'] = document
    parts['_rels/.rels'] = f'<Relationships xmlns="{REL}"><Relationship Id="rIdOffice" Type="{R}/officeDocument" Target="word/document.xml"/><Relationship Id="rIdCore" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/></Relationships>'
    rels = f'<Relationship Id="rIdStyles" Type="{R}/styles" Target="styles.xml"/>'
    parts['word/styles.xml'] = f'<w:styles xmlns:w="{W}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style><w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style></w:styles>'
    parts['docProps/core.xml'] = '<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Probe Title</dc:title><dc:creator>Probe Author</dc:creator></cp:coreProperties>'
    if name in ('image','combined'):
        parts['word/media/pixel.png'] = PNG
        rels += f'<Relationship Id="rIdImage" Type="{R}/image" Target="media/pixel.png"/>'
    if hf:
        for kind in ('header','footer'):
            tag = 'hdr' if kind=='header' else 'ftr'
            parts[f'word/{kind}1.xml'] = f'<w:{tag} xmlns:w="{W}">{p(kind.upper()+"-SENTINEL")}</w:{tag}>'
            rels += f'<Relationship Id="rId{kind.title()}" Type="{R}/{kind}" Target="{kind}1.xml"/>'
            overrides.append((f'/word/{kind}1.xml',f'application/vnd.openxmlformats-officedocument.wordprocessingml.{kind}+xml'))
    if name in ('unknown_xml','combined'):
        parts['customXml/item1.xml'] = '<probe xmlns="urn:probe">KEEP-EXACTLY</probe>'
        rels += f'<Relationship Id="rIdCustom" Type="{R}/customXml" Target="../customXml/item1.xml"/>'
    parts['word/_rels/document.xml.rels'] = f'<Relationships xmlns="{REL}">{rels}</Relationships>'
    parts['[Content_Types].xml'] = f'<Types xmlns="{CT}"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/>'+''.join(f'<Override PartName="{n}" ContentType="{t}"/>' for n,t in overrides)+'</Types>'
    with ZipFile(ROOT/'fixtures'/f'{name}.docx','w',ZIP_DEFLATED) as z:
        for part, data in sorted(parts.items()):
            z.writestr(part, data)

if __name__ == '__main__':
    (ROOT/'fixtures').mkdir(exist_ok=True)
    for name, content in cases.items(): fixture(name, content)
    print(f'Generated {len(cases)} fixtures')
