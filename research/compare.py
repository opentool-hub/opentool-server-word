"""Compare raw package parts and selected structural sentinels after probe."""
from pathlib import Path
from zipfile import ZipFile
from xml.etree import ElementTree as ET
import json

ROOT = Path(__file__).resolve().parent
W = '{http://schemas.openxmlformats.org/wordprocessingml/2006/main}'

def parts(path):
    with ZipFile(path) as z:
        assert z.testzip() is None
        return {n:z.read(n) for n in z.namelist()}

def shape(p):
    try: root = ET.fromstring(p['word/document.xml'])
    except ET.ParseError as e: return {'parse_error':str(e)}
    return {
        'paragraphs':len(root.findall('.//'+W+'p')),
        'tables':len(root.findall('.//'+W+'tbl')),
        'drawings':len(root.findall('.//'+W+'drawing')),
        'media':len([n for n in p if n.startswith('word/media/') and not n.endswith('/')]),
        'opaque_sentinel':b'OPAQUE-CONTENT' in p['word/document.xml'],
        'body_text': [''.join(e.itertext()) for e in root.findall('.//'+W+'t')],
    }

result = {}
for fixture in sorted((ROOT/'fixtures').glob('*.docx')):
    original = parts(fixture)
    row = {}
    for path in sorted((ROOT/'results/output').glob(f'{fixture.stem}.*.docx')):
        _, engine, operation, _ = path.name.split('.')
        new = parts(path)
        malformed = []
        for name, data in new.items():
            if name.endswith(('.xml','.rels')):
                try: ET.fromstring(data)
                except ET.ParseError: malformed.append(name)
        row[f'{engine}.{operation}'] = {
            'unchanged_parts': sorted(n for n in original if n in new and original[n]==new[n]),
            'changed_parts': sorted(n for n in original if n in new and original[n]!=new[n]),
            'removed_parts': sorted(original.keys()-new.keys()),
            'added_parts': sorted(new.keys()-original.keys()),
            'malformed_xml':malformed,
            'shape':shape(new),
        }
    result[fixture.stem] = {'original_shape':shape(original),'outputs':row}
(ROOT/'results/comparison.json').write_text(json.dumps(result, indent=2, ensure_ascii=False)+'\n')
for engine in ['openooxml','office_oxide','docx_rs','local_patch_spike']:
    rows=[r['outputs'][engine+'.noop'] for r in result.values() if engine+'.noop' in r['outputs']]
    print(engine, 'noop files',len(rows),'all parts identical',sum(not r['changed_parts'] and not r['removed_parts'] and not r['added_parts'] for r in rows), 'opaque retained',sum(r['shape'].get('opaque_sentinel',False) for r in rows), 'malformed XML files',sum(bool(r['malformed_xml']) for r in rows))
print('Full results: research/results/comparison.json')

# Acceptance checks for this spike, not a claim of complete editor conformance.
probe=json.loads((ROOT/'results/probe.json').read_text())
for name, case in result.items():
    if name=='field_boundary':
        assert 'error' in probe[name]['local_patch_spike']
        continue
    edited=case['outputs']['local_patch_spike.edit']
    assert not edited['removed_parts'] and not edited['added_parts']
    assert not edited['malformed_xml']
    assert set(edited['changed_parts']) <= {'word/document.xml'}
    assert not case['outputs']['local_patch_spike.noop']['changed_parts']
    if name=='tab_boundary': assert probe[name]['local_patch_spike']['replacements']==0
    else: assert probe[name]['local_patch_spike']['replacements']==1
assert probe['alternate_prefix']['office_oxide']['replacements']==0
assert probe['tab_boundary']['office_oxide']['replacements']==1
assert probe['field_boundary']['office_oxide']['replacements']==1
assert probe['id_plain']['openooxml']['edit']['ok']
assert 'error' in probe['id_cross_run']['openooxml']['edit']
assert 'customXml/item1.xml' in result['combined']['outputs']['docx_rs.noop']['removed_parts']
assert not result['combined']['outputs']['docx_rs.noop']['shape']['opaque_sentinel']
assert probe['protocol']['sdk_accepts_spec_request']
assert probe['protocol']['matches_spec_jsonrpc']
assert not probe['protocol']['has_error_null']
print('Spike package-preservation and observed-library-behavior assertions passed')
