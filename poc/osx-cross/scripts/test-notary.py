#!/usr/bin/env python3
"""Runs `osx-cross notarize` against a fake of Apple's notary API and S3. It proves the flow, not that Apple agrees."""
import base64, hashlib, http.server, json, subprocess, sys, tempfile, threading

binary = sys.argv[1]
state = {}


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_): pass

    def reply(self, value):
        body = json.dumps(value).encode() if not isinstance(value, bytes) else value
        self.send_response(200); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)

    def body(self): return self.rfile.read(int(self.headers["Content-Length"]))

    def check_token(self):
        header, claims, signature = self.headers["Authorization"].removeprefix("Bearer ").split(".")
        decode = lambda s: base64.urlsafe_b64decode(s + "=" * (-len(s) % 4))
        assert json.loads(decode(header)) == {"alg": "ES256", "kid": "KEY1", "typ": "JWT"}
        claims = json.loads(decode(claims))
        assert claims["iss"] == "ISSUER" and claims["aud"] == "appstoreconnect-v1" and claims["exp"] - claims["iat"] <= 1200
        assert len(decode(signature)) == 64

    def do_POST(self):
        self.check_token(); state["request"] = json.loads(self.body())
        self.reply({"data": {"id": "sub-1", "attributes": {"awsAccessKeyId": "AK", "awsSecretAccessKey": "SK", "awsSessionToken": "ST",
                                                          "bucket": "b", "object": "prod/x/sub-1"}}})

    def do_PUT(self):
        assert self.path == "/prod/x/sub-1" and self.headers["Host"] == "b.s3.us-west-2.amazonaws.com", (self.path, self.headers["Host"])
        assert self.headers["Authorization"].startswith("AWS4-HMAC-SHA256 Credential=AK/")
        assert hashlib.sha256(self.body()).hexdigest() == state["request"]["sha256"]
        self.reply({})

    def do_GET(self):
        if self.path == "/log": return self.reply(b'{"issues": ["not signed"]}')
        self.check_token()
        if self.path.endswith("/logs"): return self.reply({"data": {"attributes": {"developerLogUrl": f"{url}/log"}}})
        state["polls"] = state.get("polls", 0) + 1
        self.reply({"data": {"attributes": {"status": "In Progress" if state["polls"] < 3 else state["verdict"]}}})


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
url = f"http://127.0.0.1:{server.server_port}"
threading.Thread(target=server.serve_forever, daemon=True).start()
with tempfile.TemporaryDirectory() as tmp:
    subprocess.run(f"openssl ecparam -name prime256v1 -genkey -noout | openssl pkcs8 -topk8 -nocrypt -out {tmp}/key.p8", shell=True, check=True)
    open(f"{tmp}/app.zip", "wb").write(b"zip" * 1000)
    for verdict, code in (("Accepted", 0), ("Invalid", 1)):
        state.clear(); state["verdict"] = verdict
        r = subprocess.run([binary, "notarize", f"{tmp}/app.zip", "--key", f"{tmp}/key.p8", "--key-id", "KEY1", "--issuer", "ISSUER",
                            "--api-url", url, "--s3-url", url, "--poll-seconds", "0"], capture_output=True, text=True)
        print(r.stdout + r.stderr)
        assert r.returncode == code and state["polls"] == 3 and (code == 0 or "not signed" in r.stderr)
print("notary flow ok (mock server)")
