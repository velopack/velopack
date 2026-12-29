#!/usr/bin/env python3
"""Checks a flat package without Apple's tools: checksums, signatures, and the bill of materials against the payload.

usage: check-pkg.py <pkg> [--ca ca.pem]
"""
import argparse, base64, gzip, hashlib, struct, subprocess, sys, tempfile, zlib
import xml.etree.ElementTree as ET

p = argparse.ArgumentParser()
p.add_argument("pkg")
p.add_argument("--ca")
args = p.parse_args()
errors = []


def expect(ok, what):
    if not ok: errors.append(what)


def openssl(*command):
    r = subprocess.run(["openssl", *command], capture_output=True, text=True)
    expect(r.returncode == 0, f"openssl {command[0]}: {r.stdout.strip()} {r.stderr.strip()}")


def cksum(data):
    r = subprocess.run(["cksum"], input=data, capture_output=True, check=True)
    return int(r.stdout.split()[0])


pkg = open(args.pkg, "rb").read()
magic, header, _, packed, unpacked, algorithm = struct.unpack_from(">4sHHQQI", pkg)
expect(magic == b"xar!" and algorithm == 1, "xar header")
packed_toc, heap = pkg[header:header + packed], pkg[header + packed:]
toc = zlib.decompress(packed_toc)
expect(len(toc) == unpacked, "size of the table of contents")
toc = ET.fromstring(toc).find("toc")
checksum = hashlib.sha1(packed_toc).digest()
expect(heap[:20] == checksum, "checksum of the table of contents")

members, extents = {}, [(0, 20)]


def collect(node, prefix):
    for f in node.findall("file"):
        name = prefix + f.findtext("name")
        if (d := f.find("data")) is not None:
            offset, size = int(d.findtext("offset")), int(d.findtext("size"))
            members[name] = heap[offset:offset + size]
            extents.append((offset, size))
            expect(d.findtext("archived-checksum") == hashlib.sha1(members[name]).hexdigest(), f"checksum of {name}")
        collect(f, name + "/")


collect(toc, "")
ns = "{http://www.w3.org/2000/09/xmldsig#}"
signatures = [s for s in toc if s.tag in ("signature", "x-signature")]
expect(len(signatures) == (2 if args.ca else 0), f"{len(signatures)} signatures")
for s in signatures if args.ca else []:
    offset, size = int(s.findtext("offset")), int(s.findtext("size"))
    extents.append((offset, size))
    with tempfile.TemporaryDirectory() as t:
        path = lambda n, b: (open(f"{t}/{n}", "wb").write(b), f"{t}/{n}")[1]
        certs = [base64.b64decode(c.text) for c in s.iter(ns + "X509Certificate")]
        pem = path("cert.pem", b"-----BEGIN CERTIFICATE-----\n" + base64.encodebytes(certs[0]) + b"-----END CERTIFICATE-----\n")
        value, content = path("signature", heap[offset:offset + size]), path("checksum", checksum)
        openssl("verify", "-purpose", "any", "-ignore_critical", "-CAfile", args.ca, pem)
        if s.get("style") == "RSA":
            openssl("pkeyutl", "-verify", "-certin", "-inkey", pem, "-pkeyopt", "digest:sha1", "-in", content, "-sigfile", value)
        else:
            openssl("cms", "-verify", "-binary", "-inform", "DER", "-in", value, "-content", content, "-CAfile", args.ca, "-purpose", "any", "-ignore_critical", "-out", "/dev/null")
end = 0
for offset, size in sorted(extents):
    expect(offset == end, f"gap or overlap in the xar at {offset}")
    end = offset + size
expect(end == len(heap), "data after the last member")


def cpio(data):
    at, result = 0, {}
    while True:
        h = data[at:at + 76].decode()
        assert h[:6] == "070707", "cpio header"
        mode, mtime, name_size, size = int(h[18:24], 8), int(h[48:59], 8), int(h[59:65], 8), int(h[65:76], 8)
        name = data[at + 76:at + 76 + name_size - 1].decode()
        at += 76 + name_size
        if name == "TRAILER!!!": return result
        result[name] = (mode, mtime, data[at:at + size])
        at += size


def bom(b):
    index, _, variables, _ = struct.unpack_from(">4I", b, 16)
    block = lambda i: (lambda o, n: b[o:o + n])(*struct.unpack_from(">2I", b, index + 4 + i * 8))
    names, at = {}, variables + 4
    for _ in range(struct.unpack_from(">I", b, variables)[0]):
        i, n = struct.unpack_from(">IB", b, at)
        names[b[at + 5:at + 5 + n].decode()], at = i, at + 5 + n
    node, count = struct.unpack_from(">4x2I", block(names["Paths"]), 4)[0], struct.unpack_from(">I", block(names["Paths"]), 16)[0]
    while not struct.unpack_from(">H", block(node))[0]: node = struct.unpack_from(">I", block(node), 12)[0]
    ids, result, order = {}, {}, []
    while node:
        leaf = block(node)
        _, n, node = struct.unpack_from(">HHI", leaf)
        for i in range(n):
            record, key = struct.unpack_from(">2I", leaf, 12 + i * 8)
            entry, info = struct.unpack(">2I", block(record))
            parent, name = struct.unpack_from(">I", block(key))[0], block(key)[4:-1].decode()
            order.append((parent, name.encode()))
            ids[entry] = (parent, name)
            kind, _, _, mode, uid, gid, mtime, size, _, crc, link = struct.unpack_from(">BBHHIIIIBII", block(info))
            result[entry] = (mode, uid, gid, mtime, size, crc, block(info)[31:31 + link - 1].decode() if link else None)
    expect(order == sorted(order) and len(order) == count, "the bill of materials is not sorted, or its count is wrong")
    full = lambda i: ids[i][1] if ids[i][0] == 0 else full(ids[i][0]) + "/" + ids[i][1]
    return {full(i): v for i, v in result.items()}


payload, listed = cpio(gzip.decompress(members["1.pkg/Payload"])), bom(members["1.pkg/Bom"])
expect(payload.keys() == listed.keys(), f"only in the payload or the bill of materials: {sorted(payload.keys() ^ listed.keys())[:5]}")
for name in payload.keys() & listed.keys():
    mode, mtime, data = payload[name]
    is_dir, is_link = mode & 0o170000 == 0o040000, mode & 0o170000 == 0o120000
    wanted = (mode, 0, 0, mtime, len(data), 0 if is_dir else cksum(data), data.decode() if is_link else None)
    expect(listed[name] == wanted, f"bill of materials of {name}: {listed[name]}, expected {wanted}")
info = ET.fromstring(members["1.pkg/PackageInfo"])
expect(int(info.find("payload").get("numberOfFiles")) == len(payload), "numberOfFiles")
ET.fromstring(members["Distribution"])
scripts = cpio(gzip.decompress(members["1.pkg/Scripts"])) if "1.pkg/Scripts" in members else {}
expect(bool(scripts) == (info.find("scripts") is not None), "Scripts is not mentioned in PackageInfo")
print(f"{args.pkg}: {', '.join(members)}; {len(payload)} files, {len(signatures)} signatures")
for e in errors: print("  ERROR", e)
sys.exit(1 if errors else 0)
