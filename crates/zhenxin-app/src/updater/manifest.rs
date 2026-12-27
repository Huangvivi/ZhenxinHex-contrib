//! A mirror can transport the signed envelope, never supply the trust root or execution URL.
use super::{
    canonical_installer_name, is_sha256_hex, ReleaseInfo, GITHUB_REPO, MAX_INSTALLER_BYTES,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use ring::signature::{UnparsedPublicKey, ED25519};
use semver::Version;
use serde::Deserialize;

pub(super) const FILENAME: &str = "ZhenxinHex-update.json";
const PUBLIC_KEY: &str = include_str!("../../../../.github/update-public-key.txt");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    payload: String,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    repository: String,
    version: String,
    installer: String,
    size: u64,
    sha256: String,
}

pub(super) fn verify(raw: &[u8]) -> Result<ReleaseInfo, String> {
    let key = STANDARD
        .decode(PUBLIC_KEY.trim())
        .map_err(|_| "内置公钥格式无效")?;
    verify_with_key(raw, &key)
}

fn verify_with_key(raw: &[u8], key: &[u8]) -> Result<ReleaseInfo, String> {
    let env: Envelope = serde_json::from_slice(raw).map_err(|_| "更新清单格式无效")?;
    let payload = STANDARD.decode(env.payload).map_err(|_| "清单编码无效")?;
    let sig = STANDARD.decode(env.signature).map_err(|_| "签名编码无效")?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(&payload, &sig)
        .map_err(|_| "更新清单签名无效")?;
    let m: Manifest = serde_json::from_slice(&payload).map_err(|_| "更新清单字段无效")?;
    let version = Version::parse(&m.version).map_err(|_| "清单版本无效")?;
    if m.repository != GITHUB_REPO
        || !version.pre.is_empty()
        || !version.build.is_empty()
        || m.version != version.to_string()
        || m.installer != canonical_installer_name(&m.version)
        || !(1..=MAX_INSTALLER_BYTES).contains(&m.size)
        || !is_sha256_hex(&m.sha256)
    {
        return Err("清单与本仓库稳定版安装包不匹配".into());
    }
    let tag = format!("v{}", m.version);
    Ok(ReleaseInfo {
        installer_url: format!(
            "https://github.com/{GITHUB_REPO}/releases/download/{tag}/{}",
            m.installer
        ),
        html_url: format!("https://github.com/{GITHUB_REPO}/releases/tag/{tag}"),
        version: m.version,
        tag_name: tag,
        installer_name: m.installer,
        installer_size: Some(m.size),
        signed_sha256: Some(m.sha256.to_ascii_lowercase()),
        notes: "更新清单已通过发布签名验证。完整更新说明请查看 GitHub Release。".into(),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::digest::{digest, SHA256};
    use ring::rand::{SecureRandom as _, SystemRandom};
    use ring::signature::{Ed25519KeyPair, KeyPair as _};
    use serde_json::{json, Value};
    use std::{
        fs, io,
        path::{Path, PathBuf},
        process::{Command, Stdio},
    };

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new(rng: &SystemRandom) -> Self {
            let mut nonce = [0; 16];
            rng.fill(&mut nonce).expect("generate test directory nonce");
            let suffix = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(nonce);
            let path = std::env::temp_dir().join(format!("zhenxin-update-test-{suffix}"));
            fs::create_dir(&path).expect("create unique test directory");
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn node() -> Command {
        let mut command = Command::new("node");
        command
            .env_remove("UPDATE_SIGNING_KEY")
            .env_remove("NODE_OPTIONS")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    // Generate PKCS#8 using the same Node/OpenSSL implementation that loads it.
    // Only the raw public key is written to disk.
    const SIGN_TEST_FIXTURE: &str = r#"
const { generateKeyPairSync } = require('node:crypto');
const { spawnSync } = require('node:child_process');
const { writeFileSync } = require('node:fs');
const { publicKey, privateKey } = generateKeyPairSync('ed25519');
const publicBytes = Buffer.from(publicKey.export({ format: 'jwk' }).x, 'base64url');
writeFileSync('update-public-key.txt', publicBytes.toString('base64'));

const result = spawnSync(process.execPath, process.argv.slice(1), {
  env: {
    ...process.env,
    UPDATE_SIGNING_KEY: privateKey.export({ type: 'pkcs8', format: 'der' }).toString('base64'),
  },
  stdio: 'ignore',
  timeout: 10_000,
});
process.exitCode = result.status ?? 1;
"#;

    #[test]
    fn node_sign_update_interoperates_with_rust_verifier() {
        match node().arg("--version").status() {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                eprintln!("Skipping signing interoperability test: Node.js is not on PATH");
                return;
            }
            result => assert!(
                result.expect("launch Node.js").success(),
                "Node.js version probe failed"
            ),
        }

        let rng = SystemRandom::new();
        let temp = TestDirectory::new(&rng);
        let scripts = temp.0.join("scripts");
        let assets = temp.0.join("release assets");
        fs::create_dir(&scripts).unwrap();
        fs::create_dir(&assets).unwrap();
        let script = scripts.join("sign-update.mjs");
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/scripts/sign-update.mjs"),
            &script,
        )
        .expect("copy the release signing script");

        let version = "1.2.3";
        let installer = canonical_installer_name(version);
        let fixture = b"ZhenxinHex signing interoperability fixture\0\xff\n";
        fs::write(assets.join(&installer), fixture).unwrap();
        let status = node()
            .current_dir(&temp.0)
            .args(["-e", SIGN_TEST_FIXTURE, "--"])
            .arg(&script)
            .arg(version)
            .arg(&assets)
            .status()
            .expect("run Node.js release signer");
        assert!(
            status.success(),
            "Node.js release signer exited with {status}"
        );

        let public_key = fs::read_to_string(temp.0.join("update-public-key.txt"))
            .expect("read the temporary test public key");
        let public_key = STANDARD
            .decode(public_key.trim())
            .expect("decode the test public key");
        let raw = fs::read(assets.join(FILENAME)).expect("read generated update envelope");
        let release =
            verify_with_key(&raw, &public_key).expect("verify Node.js signature with test key");
        let sha256: String = digest(&SHA256, fixture)
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(release.version, version);
        assert_eq!(release.tag_name, format!("v{version}"));
        assert_eq!(release.installer_name, installer);
        assert_eq!(
            release.installer_url,
            format!("https://github.com/{GITHUB_REPO}/releases/download/v{version}/{installer}")
        );
        assert_eq!(release.installer_size, Some(fixture.len() as u64));
        assert_eq!(release.signed_sha256.as_deref(), Some(sha256.as_str()));
        assert!(release.can_install() && !release.official_verified);
    }

    fn sign(data: &Value, key: &Ed25519KeyPair) -> Vec<u8> {
        let bytes = serde_json::to_vec(data).unwrap();
        serde_json::to_vec(&json!({"payload": STANDARD.encode(&bytes),
            "signature": STANDARD.encode(key.sign(&bytes).as_ref())}))
        .unwrap()
    }

    #[test]
    fn rejects_tampering_wrong_key_and_invalid_signed_fields() {
        let key = Ed25519KeyPair::from_seed_unchecked(&[42; 32]).unwrap();
        let public = key.public_key().as_ref();
        let data = json!({"repository":GITHUB_REPO, "version":"1.2.3", "installer":canonical_installer_name("1.2.3"),
            "size":123,"sha256":"ab".repeat(32)});
        let envelope = sign(&data, &key);
        let r = verify_with_key(&envelope, public).unwrap();
        assert!(r.can_install() && !r.official_verified);
        assert_eq!(r.installer_size, Some(123));
        assert_eq!(STANDARD.decode(PUBLIC_KEY.trim()).unwrap().len(), 32);
        assert!(verify(&envelope).is_err());
        for (field, value) in [
            ("repository", json!("other/repo")),
            ("sha256", json!("aa")),
            ("version", json!("2.0.0-beta")),
            ("version", json!("1.2.3+dev")),
            ("installer", json!("../x.exe")),
            ("size", json!(0)),
            ("size", json!(MAX_INSTALLER_BYTES + 1)),
        ] {
            let mut bad = data.clone();
            bad[field] = value;
            if field == "version" {
                bad["installer"] = json!(canonical_installer_name(bad[field].as_str().unwrap()));
            }
            assert!(verify_with_key(&sign(&bad, &key), public).is_err());
        }
        let mut changed: Value = serde_json::from_slice(&envelope).unwrap();
        let mut modified = data;
        modified["size"] = json!(321);
        changed["payload"] = json!(STANDARD.encode(serde_json::to_vec(&modified).unwrap()));
        assert!(verify_with_key(&serde_json::to_vec(&changed).unwrap(), public).is_err());
    }
}
