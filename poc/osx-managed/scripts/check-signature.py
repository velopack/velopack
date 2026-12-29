#!/usr/bin/env python3
"""Checks the code signature of an .app without Apple's tools, sharing no code with either signer.

usage: check-signature.py <app> [--ca ca.pem] [--compare other.app]
Every page hash, special slot, CMS attribute and CodeResources entry is recomputed from the files, and the CMS signature
is verified by openssl. This cannot replace codesign --verify; it finds most mistakes before a Mac is needed.
--compare lists the differences with the same app signed by another tool; that is information, not a failure.
"""
import argparse, base64, hashlib, os, plistlib, re, struct, subprocess, sys, tempfile

p = argparse.ArgumentParser()
p.add_argument("app")
p.add_argument("--ca")
p.add_argument("--compare")
args = p.parse_args()
OIDS = {bytes.fromhex("2a864886f763640901"): "cdhashes", bytes.fromhex("2a864886f763640902"): "cdhash2",
        bytes.fromhex("2a864886f70d010910020e"): "timestamp", bytes.fromhex("2a864886f70d010905"): "signingTime"}
SHA256 = bytes.fromhex("608648016503040201")


def der(b):
    """(tag, value) of each TLV in b."""
    i = 0
    while i < len(b):
        tag, n, i = b[i], b[i + 1], i + 2
        if n & 0x80:
            k = n & 0x7F
            n, i = int.from_bytes(b[i:i + k], "big"), i + k
        assert i + n <= len(b), "DER runs over its end"
        yield tag, b[i:i + n]
        i += n


def entitlements_from_der(b):
    def value(tag, v):
        if tag == 0x01: return v != b"\0"
        if tag == 0x02: return int.from_bytes(v, "big", signed=True)
        if tag == 0x0C: return v.decode()
        if tag == 0x30: return [value(*x) for x in der(v)]
        assert tag == 0xB0, f"tag {tag:#x} in entitlements"
        pairs = [list(der(x)) for _, x in der(v)]
        keys = [k[1] for k, _ in pairs]
        assert keys == sorted(keys), "DER entitlements are not sorted"
        return {k[1].decode(): value(*x) for k, x in pairs}
    (tag, body), = der(b)
    version, d = der(body)
    assert tag == 0x70 and version == (2, b"\1"), "DER entitlements header"
    return value(*d)


def attributes(cms):
    """Signed and unsigned attributes of the only signer, by name, as lists of encoded values."""
    signed_data = list(der(list(der(list(der(cms))[0][1]))[1][1]))[0][1]
    signers = [v for t, v in der(signed_data) if t == 0x31][-1]
    (_, signer), = der(signers)
    result = {}
    for t, v in der(signer):
        if t in (0xA0, 0xA1):
            for _, a in der(v):
                (_, oid), (_, values) = der(a)
                result[OIDS.get(oid, oid.hex())] = list(der(values))
    return result


class App:
    def __init__(self, path, ca):
        self.path, self.ca, self.errors, self.code, self.bundles = os.path.abspath(path), ca, [], {}, {}
        # A bundle's Info.plist and CodeResources are hashed into its main executable
        self.main = {}
        for d, _, files in os.walk(self.path):
            if d.endswith("/_CodeSignature") and "CodeResources" in files:
                root = d[:-len("/_CodeSignature")]
                info = next(f for f in (root + "/Info.plist", root + "/Resources/Info.plist") if os.path.isfile(f))
                exe = plistlib.load(open(info, "rb"))["CFBundleExecutable"]
                exe = next(f for f in (f"{root}/MacOS/{exe}", f"{root}/{exe}") if os.path.isfile(f))
                self.main[exe] = (root, info)
        for d, _, files in os.walk(self.path):
            for f in (os.path.join(d, f) for f in files):
                if ".dSYM/" in f:
                    continue  # debug symbols are data, not code
                if os.path.islink(f):
                    target = os.path.realpath(f)
                    self.expect(os.path.exists(target) and target.startswith(self.path + "/"), f, "link leaves the app or dangles")
                elif self.is_macho(f):
                    self.check_macho(f)
        self.expect(any(self.path == os.path.dirname(r) for r, _ in self.main.values()), self.path, "the app is not sealed")
        for exe, (root, _) in self.main.items():
            self.check_seal(root, exe)

    def expect(self, ok, path, what):
        if not ok: self.errors.append(f"{os.path.relpath(path, self.path)}: {what}")
        return ok

    @staticmethod
    def is_macho(f):
        b = open(f, "rb").read(8)
        return len(b) == 8 and (b[:4] == b"\xcf\xfa\xed\xfe" or (b[:4] == b"\xca\xfe\xba\xbe" and struct.unpack(">I", b[4:])[0] < 20))

    def check_macho(self, f):
        data = open(f, "rb").read()
        if data[:4] == b"\xcf\xfa\xed\xfe":
            slices = [data]
        else:
            slices, end = [], 0
            for i in range(struct.unpack_from(">I", data, 4)[0]):
                _, _, off, size, align = struct.unpack_from(">5I", data, 8 + i * 20)
                self.expect(off % (1 << align) == 0 and off >= end and off + size <= len(data), f, "slices overlap or are not aligned")
                slices.append(data[off:off + size])
                end = off + size
            self.expect(end == len(data), f, "data after the last slice")
        for s in slices:
            try:
                self.check_slice(f, s)
            except (AssertionError, struct.error, ValueError, LookupError) as e:
                self.expect(False, f, f"cannot be parsed: {e!r}")

    def check_slice(self, f, m):
        cpu, _, kind, ncmds, sizeofcmds = struct.unpack_from("<5I", m, 4)
        at, sig, linkedit, text, embedded = 32, None, None, None, None
        for _ in range(ncmds):
            cmd, size = struct.unpack_from("<2I", m, at)
            if cmd == 0x1D: sig = struct.unpack_from("<2I", m, at + 8)
            if cmd == 0x19:
                name = m[at + 8:at + 24].rstrip(b"\0")
                seg = struct.unpack_from("<4Q", m, at + 24)  # vmaddr vmsize fileoff filesize
                if name == b"__LINKEDIT": linkedit = seg
                if name == b"__TEXT": text = seg
                for s in range(at + 72, at + 72 + struct.unpack_from("<I", m, at + 64)[0] * 80, 80):
                    if m[s:s + 32] == b"__info_plist".ljust(16, b"\0") + b"__TEXT".ljust(16, b"\0"):
                        n, off = struct.unpack_from("<QI", m, s + 40)
                        embedded = m[off:off + n]
            at += size
        if not self.expect(sig, f, "is not signed"): return
        self.expect(at == 32 + sizeofcmds, f, "sizeofcmds")
        self.expect(sum(sig) == len(m) and linkedit[2] + linkedit[3] == len(m), f, "the signature or __LINKEDIT does not end the file")
        self.expect(linkedit[1] >= linkedit[3], f, "__LINKEDIT vmsize")
        sb = m[sig[0]:]
        magic, length, count = struct.unpack_from(">3I", sb)
        self.expect(magic == 0xFADE0CC0 and length <= sig[1], f, "superblob header")
        blobs, end = {}, 12 + 8 * count
        for i in range(count):
            slot, off = struct.unpack_from(">2I", sb, 12 + 8 * i)
            n = struct.unpack_from(">I", sb, off + 4)[0]
            self.expect(off == end, f, f"gap or overlap before blob {slot:#x}")
            blobs[slot], end = sb[off:off + n], off + n
        self.expect(end == length, f, "superblob length")
        magics = {0: 0xFADE0C02, 2: 0xFADE0C01, 5: 0xFADE7171, 7: 0xFADE7172, 0x10000: 0xFADE0B01}
        for slot, b in blobs.items():
            self.expect(struct.unpack_from(">I", b)[0] == magics.get(slot), f, f"magic of blob {slot:#x}")

        cd = blobs[0]
        (_, _, version, flags, hash_off, ident_off, nspecial, ncode, limit, hsize, htype, platform, page, _, _, team_off, _, limit64,
         seg_base, seg_limit, seg_flags, runtime, _) = struct.unpack_from(">9I4B4I4Q2I", cd)
        cstr = lambda o: cd[o:cd.index(b"\0", o)].decode() if o else None
        self.expect(version == 0x20500 and (hsize, htype) == (32, 2) and limit == sig[0], f, "code directory header")
        self.expect((seg_base, seg_limit) == text[2:] and seg_flags & 1 == (kind == 2), f, "executable segment")
        self.expect(hash_off + ncode * 32 == len(cd) and ncode == -(-limit >> page), f, "number of page hashes")
        hashes = [cd[hash_off + i * 32:][:32] for i in range(-nspecial, ncode)]
        for i in range(ncode):
            if hashes[nspecial + i] != hashlib.sha256(m[i << page:min((i + 1) << page, limit)]).digest():
                self.expect(False, f, f"hash of page {i}")
        sealed = blobs | ({1: embedded} if embedded else {})
        if f in self.main:
            root, info = self.main[f]
            sealed |= {1: open(info, "rb").read(), 3: open(root + "/_CodeSignature/CodeResources", "rb").read()}
        for slot in range(1, max(nspecial, 7) + 1):
            stored = hashes[nspecial - slot] if slot <= nspecial else b"\0" * 32
            wanted = hashlib.sha256(sealed[slot]).digest() if slot in sealed else b"\0" * 32
            self.expect(stored == wanted, f, f"hash of special slot {slot}")
        ent = plistlib.loads(blobs[5][8:]) if 5 in blobs else None
        if 5 in blobs or 7 in blobs:
            self.expect(5 in blobs and 7 in blobs and entitlements_from_der(blobs[7][8:]) == ent, f, "XML and DER entitlements differ")
            self.expect(kind == 2, f, "entitlements on code that is not an executable")

        full = hashlib.sha256(cd).digest()
        cms = blobs.get(0x10000, b"")[8:]
        self.expect(bool(flags & 2) == (not cms), f, "the ad-hoc flag does not match the CMS signature")
        self.expect(bool(cms) == bool(self.ca), f, "signed with a certificate or not, unlike expected")
        a = {}
        if cms:
            a = attributes(cms)
            self.expect(plistlib.loads(a["cdhashes"][0][1])["cdhashes"] == [full[:20]], f, "cdhashes attribute")
            (_, oid), (_, digest) = der(a["cdhash2"][0][1])
            self.expect((oid, digest) == (SHA256, full), f, "cdhash2 attribute")
            if self.ca:
                with tempfile.TemporaryDirectory() as t:
                    open(t + "/cd", "wb").write(cd)
                    open(t + "/cms", "wb").write(cms)
                    r = subprocess.run(["openssl", "cms", "-verify", "-binary", "-inform", "DER", "-in", t + "/cms", "-content", t + "/cd",
                                        "-CAfile", self.ca, "-purpose", "any", "-ignore_critical", "-out", "/dev/null"], capture_output=True, text=True)
                    self.expect(r.returncode == 0, f, f"openssl: {r.stderr.strip()}")
        self.code.setdefault(f, []).append(dict(
            cpu=hex(cpu), cdhash=full[:20], identifier=cstr(ident_off), team=cstr(team_off), flags=hex(flags), segment=(seg_base, seg_limit, seg_flags),
            runtime=hex(runtime), pages=ncode, linkedit=linkedit[:3], requirements=blobs[2].hex(), blobs=sorted(map(hex, blobs)),
            attributes=sorted(set(a) - {"signingTime"}), entitlements=blobs.get(5), entitlements_der=blobs.get(7),
            # the first page holds the load commands, the last one the end of what is signed
            contents=hashlib.sha256(m[4096:limit]).hexdigest()))

    def check_seal(self, root, exe):
        seal = plistlib.load(open(root + "/_CodeSignature/CodeResources", "rb"))
        self.bundles[root] = seal

        def rule_for(rel, rules):
            best = None
            for pattern, r in rules.items():
                r = r if isinstance(r, dict) else {}
                if re.search(pattern, rel) and (best is None or r.get("weight", 1) > best.get("weight", 1)): best = r
            return best

        found, found1 = {}, {}

        def visit(d, prefix):
            for e in sorted(os.scandir(d), key=lambda e: e.name):
                rel = prefix + e.name
                if rel == "_CodeSignature" or e.path == exe: continue
                rule = rule_for(rel, seal["rules2"])
                nested = rule is not None and rule.get("nested")
                if e.is_dir(follow_symlinks=False):
                    # codesign takes a directory with a dot in its name for a bundle, where nested code belongs
                    if "." in e.name and nested: found[rel] = self.nested_code(e.path)
                    else: visit(e.path, rel + "/")
                    continue
                rule1 = rule_for(rel, seal["rules"])
                if rule1 is not None and not rule1.get("omit") and not e.is_symlink():
                    h = hashlib.sha1(open(e.path, "rb").read()).digest()
                    found1[rel] = {"hash": h, "optional": True} if rule1.get("optional") else h
                if rule is None or rule.get("omit"): continue
                if e.is_symlink(): found[rel] = {"symlink": os.readlink(e.path)}
                # a file that is not code may also be sealed by its hash here: codesign on macOS 26 accepts that
                elif nested and e.path in self.code: found[rel] = self.nested_code(e.path)
                else: found[rel] = {"hash2": hashlib.sha256(open(e.path, "rb").read()).digest()}
                if rule.get("optional"): found[rel]["optional"] = True

        visit(root, "")
        for name, wanted in (("files", found1), ("files2", found)):
            for rel in sorted(wanted.keys() | seal[name].keys()):
                have, want = seal[name].get(rel), wanted.get(rel)
                if have and isinstance(want, dict) and "cdhash" in want:
                    have = dict(have)
                    requirement, want = have.pop("requirement", ""), dict(want)
                    # every architecture has to satisfy it
                    ids = want.pop("all")
                    self.expect(all(h.hex() in requirement.lower() for h in ids) or "identifier" in requirement, root + "/" + rel, "requirement")
                    if have.get("cdhash") in ids: want["cdhash"] = have["cdhash"]
                self.expect(have == want, root + "/" + rel, f"{name} has {have}, expected {want}")

    def nested_code(self, path):
        exe = path
        if os.path.isdir(path):
            top = path + "/Versions/Current" if os.path.isdir(path + "/Versions") else path + "/Contents"
            exe = next((e for e, (root, _) in self.main.items() if os.path.realpath(top) == root), None)
        if not self.expect(exe in self.code, path, "is where code belongs, but is not signed code"): return {}
        hashes = [c["cdhash"] for c in self.code[exe]]
        return {"cdhash": hashes[0], "all": hashes}


app = App(args.app, args.ca)
print(f"{args.app}: {len(app.main)} bundles, {len(app.code)} Mach-O files with {sum(map(len, app.code.values()))} architectures, "
      f"{sum(len(b['files2']) for b in app.bundles.values())} sealed entries")
for e in app.errors: print("  ERROR", e)
if args.compare:
    other = App(args.compare, args.ca)
    for e in other.errors: print("  ERROR in the other", e)
    rel = lambda a, d: {os.path.relpath(k, a.path): v for k, v in d.items()}
    seen = {}
    mine, theirs = rel(app, app.code), rel(other, other.code)
    for f in sorted(mine.keys() | theirs.keys()):
        if f not in mine or f not in theirs: print("  only one signed", f); continue
        for a, b in zip(mine[f], theirs[f]):
            for k in a:
                if k != "cdhash" and a[k] != b[k]: seen.setdefault((k, str(a[k])[:300], str(b[k])[:300]) if k not in ("linkedit", "identifier", "contents", "requirements") else (k, "", ""), []).append((f, a[k], b[k]))
    for (k, a, b), files in seen.items():
        _, a, b = files[0]
        print(f"  differs in {len(files)}: {k} (e.g. {files[0][0]})\n    this:  {str(a)[:600]}\n    other: {str(b)[:600]}")
    mine, theirs = rel(app, app.bundles), rel(other, other.bundles)
    for r in sorted(mine.keys() | theirs.keys()):
        for k in ("files", "files2", "rules", "rules2"):
            a, b = mine.get(r, {}).get(k, {}), theirs.get(r, {}).get(k, {})
            code = lambda v: {x: y for x, y in v.items() if x not in ("cdhash", "requirement")} if isinstance(v, dict) and "cdhash" in v else v
            diff = [x for x in sorted(a.keys() | b.keys()) if code(a.get(x)) != code(b.get(x))]
            if diff: print(f"  {r} {k}: {len(diff)} differ, e.g. {diff[0]}: {a.get(diff[0])} / {b.get(diff[0])}")
            req = [x for x in a if x in b and isinstance(a[x], dict) and "cdhash" in a[x] and "cdhash" in b[x]
                   and re.sub("[0-9a-f]{40}", "X", a[x]["requirement"].lower()) != re.sub("[0-9a-f]{40}", "X", b[x]["requirement"].lower())]
            if req: print(f"  {r}: {len(req)} requirements have another form, e.g. {req[0]}: {a[req[0]]['requirement']} / {b[req[0]]['requirement']}")
    app.errors += other.errors
sys.exit(1 if app.errors else 0)
