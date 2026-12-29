//! `xcrun notarytool submit --wait`, over Apple's notary REST API. apple-codesign has a client too, but it pulls in the
//! AWS SDK for the one S3 upload this signs by hand.
use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use hmac::{Hmac, Mac};
use p256::{
    ecdsa::{signature::Signer, Signature, SigningKey},
    pkcs8::DecodePrivateKey,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    path::PathBuf,
    time::{Duration, Instant},
};
use time::{macros::format_description, OffsetDateTime};

#[derive(clap::Args)]
pub struct NotarizeArgs {
    /// A .zip or .pkg
    file: PathBuf,
    /// App Store Connect API key (AuthKey_XXXX.p8)
    #[arg(long)]
    key: PathBuf,
    #[arg(long)]
    key_id: String,
    #[arg(long)]
    issuer: String,
    #[arg(long, default_value_t = 4 * 60)]
    timeout_minutes: u64,
    #[arg(long, hide = true, default_value = "https://appstoreconnect.apple.com/notary/v2")]
    api_url: String,
    /// Replaces the S3 host, for tests
    #[arg(long, hide = true)]
    s3_url: Option<String>,
    #[arg(long, hide = true, default_value_t = 15)]
    poll_seconds: u64,
}

impl NotarizeArgs {
    fn token(&self) -> Result<String> {
        let pem = std::fs::read_to_string(&self.key).context("reading the API key")?;
        let key = SigningKey::from_pkcs8_pem(&pem).context("the API key is not a .p8 file")?;
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let part = |v: Value| B64.encode(v.to_string());
        let body = format!(
            "{}.{}",
            part(json!({"alg": "ES256", "kid": self.key_id, "typ": "JWT"})),
            part(json!({"iss": self.issuer, "iat": now, "exp": now + 900, "aud": "appstoreconnect-v1"}))
        );
        let sig: Signature = key.sign(body.as_bytes());
        Ok(format!("{body}.{}", B64.encode(sig.to_bytes())))
    }

    fn get(&self, path: &str) -> Result<Value> {
        let mut r = ureq::get(format!("{}{path}", self.api_url))
            .header("Authorization", format!("Bearer {}", self.token()?))
            // Without it, one connection that hangs would outlive --timeout-minutes.
            .config()
            .timeout_global(Some(Duration::from_secs(60)))
            .build()
            .call()?;
        Ok(r.body_mut().read_json()?)
    }
}

fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).unwrap();
    m.update(data.as_bytes());
    m.finalize().into_bytes().to_vec()
}

/// AWS signature v4 for a PUT whose payload is not signed (TLS and the checksum in the submission cover it).
fn s3_authorization(host: &str, path: &str, stamp: &str, id: &str, secret: &str, token: &str) -> String {
    let headers = "host;x-amz-content-sha256;x-amz-date;x-amz-security-token";
    let canonical = format!("PUT\n{path}\n\nhost:{host}\nx-amz-content-sha256:UNSIGNED-PAYLOAD\nx-amz-date:{stamp}\nx-amz-security-token:{token}\n\n{headers}\nUNSIGNED-PAYLOAD");
    let scope = format!("{}/us-west-2/s3/aws4_request", &stamp[..8]);
    let to_sign = format!("AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{:x}", Sha256::digest(canonical));
    let key = ["us-west-2", "s3", "aws4_request"]
        .iter()
        .fold(hmac(format!("AWS4{secret}").as_bytes(), &stamp[..8]), |k, p| hmac(&k, p));
    let signature: String = hmac(&key, &to_sign).iter().map(|b| format!("{b:02x}")).collect();
    format!("AWS4-HMAC-SHA256 Credential={id}/{scope}, SignedHeaders={headers}, Signature={signature}")
}

pub fn notarize(a: NotarizeArgs) -> Result<()> {
    let mut hash = Sha256::new();
    std::io::copy(&mut File::open(&a.file)?, &mut hash)?;
    let name = a.file.file_name().and_then(|n| n.to_str()).context("bad file name")?;
    let mut response = ureq::post(format!("{}/submissions", a.api_url))
        .header("Authorization", format!("Bearer {}", a.token()?))
        .send_json(json!({"sha256": format!("{:x}", hash.finalize()), "submissionName": name}))
        .context("creating the submission")?;
    let created: Value = response.body_mut().read_json()?;
    let id = created["data"]["id"].as_str().context("no submission id in Apple's response")?;
    println!("Submission {id} created, uploading {name}");

    let get = |k: &str| {
        created["data"]["attributes"][k]
            .as_str()
            .with_context(|| format!("no {k} in Apple's response"))
    };
    let host = format!("{}.s3.us-west-2.amazonaws.com", get("bucket")?);
    let path = format!("/{}", get("object")?);
    let stamp = OffsetDateTime::now_utc().format(format_description!("[year][month][day]T[hour][minute][second]Z"))?;
    let token = get("awsSessionToken")?;
    let authorization = s3_authorization(&host, &path, &stamp, get("awsAccessKeyId")?, get("awsSecretAccessKey")?, token);
    let file = File::open(&a.file)?;
    let base = a.s3_url.clone().unwrap_or_else(|| format!("https://{host}"));
    ureq::put(format!("{base}{path}"))
        .header("Host", &host)
        .header("x-amz-content-sha256", "UNSIGNED-PAYLOAD")
        .header("x-amz-date", &stamp)
        .header("x-amz-security-token", token)
        .header("Authorization", authorization)
        .header("Content-Length", file.metadata()?.len().to_string())
        .send(file)
        .context("uploading to S3")?;

    let deadline = Instant::now() + Duration::from_secs(a.timeout_minutes * 60);
    loop {
        // Apple may take hours, so one failed poll is not the end.
        let status = match a.get(&format!("/submissions/{id}")) {
            Ok(v) => v["data"]["attributes"]["status"].as_str().unwrap_or("").to_string(),
            Err(e) => format!("In Progress ({e})"),
        };
        println!("{status}");
        if status == "Accepted" {
            return Ok(());
        }
        if !status.starts_with("In Progress") {
            let url = a.get(&format!("/submissions/{id}/logs"))?["data"]["attributes"]["developerLogUrl"]
                .as_str()
                .context("no log url")?
                .to_string();
            bail!("Apple's verdict was '{status}':\n{}", ureq::get(url).call()?.body_mut().read_to_string()?);
        }
        if Instant::now() > deadline {
            bail!("submission {id} is still in progress after {} minutes", a.timeout_minutes);
        }
        std::thread::sleep(Duration::from_secs(a.poll_seconds));
    }
}
