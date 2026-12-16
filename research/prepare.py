"""Fetch and verify the ONE research-only patched dependency. Python >=3.12."""
from pathlib import Path
import hashlib
import io
import tarfile
import urllib.request

ROOT=Path(__file__).resolve().parent.parent
NAME='betteroffice-docx-edit-0.5.1'
SHA256='ff860c82f6c05835b42049cde14e34f6dc3207cdbcfc987f731538dfc13217fa'
dest=ROOT/'.research-cache'/NAME
if not dest.exists():
    url=f'https://static.crates.io/crates/betteroffice-docx-edit/{NAME}.crate'
    # Inherit the caller's network/proxy policy.
    data=urllib.request.urlopen(url,timeout=60).read()
    assert hashlib.sha256(data).hexdigest()==SHA256, 'upstream checksum mismatch'
    dest.parent.mkdir(exist_ok=True)
    with tarfile.open(fileobj=io.BytesIO(data),mode='r:gz') as tar:
        tar.extractall(dest.parent,filter='data')
p=dest/'src/resident_geometry.rs'
s=p.read_text()
before='index += index.isolate_lowest_one();'
after='index += index & index.wrapping_neg();'
if before in s:
    assert s.count(before)==1
    p.write_text(s.replace(before,after))
else:
    assert after in s, 'unexpected upstream source'
print(f'Research-only compatibility patch ready: {p}')
