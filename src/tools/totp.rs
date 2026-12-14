use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Sha256, Sha512};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OtpAlgorithm {
    Sha1,
    Sha256,
    Sha512,
}

impl OtpAlgorithm {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sha1 => "SHA1",
            Self::Sha256 => "SHA256",
            Self::Sha512 => "SHA512",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OtpKind {
    Totp,
    Hotp,
}

impl OtpKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Totp => "TOTP",
            Self::Hotp => "HOTP",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct OtpAccount {
    pub id: u64,
    pub issuer: String,
    pub account_name: String,
    pub secret: String,
    pub kind: OtpKind,
    pub algorithm: OtpAlgorithm,
    pub digits: u32,
    pub period: u64,
    pub counter: u64,
}

pub fn normalize_base32_secret(raw: &str) -> Result<String, String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '=')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if cleaned.is_empty() {
        return Err("Secret key is empty".to_string());
    }
    BASE32_NOPAD
        .decode(cleaned.as_bytes())
        .map_err(|_| "Invalid Base32 secret key".to_string())?;
    Ok(cleaned)
}

pub fn decode_base32_secret(secret: &str) -> Result<Vec<u8>, String> {
    let normalized = normalize_base32_secret(secret)?;
    BASE32_NOPAD
        .decode(normalized.as_bytes())
        .map_err(|_| "Invalid Base32 secret key".to_string())
}

fn compute_hmac(secret: &[u8], msg: &[u8; 8], algo: OtpAlgorithm) -> Vec<u8> {
    match algo {
        OtpAlgorithm::Sha1 => {
            let mut mac = Hmac::<Sha1>::new_from_slice(secret).expect("HMAC accepts any key size");
            mac.update(msg);
            mac.finalize().into_bytes().to_vec()
        }
        OtpAlgorithm::Sha256 => {
            let mut mac =
                Hmac::<Sha256>::new_from_slice(secret).expect("HMAC accepts any key size");
            mac.update(msg);
            mac.finalize().into_bytes().to_vec()
        }
        OtpAlgorithm::Sha512 => {
            let mut mac =
                Hmac::<Sha512>::new_from_slice(secret).expect("HMAC accepts any key size");
            mac.update(msg);
            mac.finalize().into_bytes().to_vec()
        }
    }
}

pub fn generate_hotp(secret_bytes: &[u8], counter: u64, digits: u32, algo: OtpAlgorithm) -> String {
    let digits = digits.clamp(6, 8);
    let msg = counter.to_be_bytes();
    let hash = compute_hmac(secret_bytes, &msg, algo);
    let offset = (hash[hash.len() - 1] & 0x0f) as usize;
    let bin = (((hash[offset] & 0x7f) as u32) << 24)
        | ((hash[offset + 1] as u32) << 16)
        | ((hash[offset + 2] as u32) << 8)
        | (hash[offset + 3] as u32);
    let modulo = 10_u32.pow(digits);
    let code = bin % modulo;
    format!("{code:0width$}", width = digits as usize)
}

pub fn generate_code_at(
    account: &OtpAccount,
    unix_secs: u64,
) -> Result<(String, Option<u64>), String> {
    let secret_bytes = decode_base32_secret(&account.secret)?;
    match account.kind {
        OtpKind::Totp => {
            let period = account.period.max(1);
            let step = unix_secs / period;
            let remaining = period - (unix_secs % period);
            let code = generate_hotp(&secret_bytes, step, account.digits, account.algorithm);
            Ok((code, Some(remaining)))
        }
        OtpKind::Hotp => {
            let code = generate_hotp(
                &secret_bytes,
                account.counter,
                account.digits,
                account.algorithm,
            );
            Ok((code, None))
        }
    }
}

pub fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn format_otp_code(code: &str) -> String {
    match code.len() {
        6 => format!("{} {}", &code[..3], &code[3..]),
        8 => format!("{} {}", &code[..4], &code[4..]),
        _ => code.to_string(),
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn parse_otpauth_uri(uri: &str) -> Result<OtpAccount, String> {
    let trimmed = uri.trim();
    let rest = trimmed
        .strip_prefix("otpauth://")
        .ok_or_else(|| "URI must start with otpauth://".to_string())?;

    let (kind_str, after_kind) = rest
        .split_once('/')
        .ok_or_else(|| "Invalid otpauth:// URI format".to_string())?;

    let kind = match kind_str.to_ascii_lowercase().as_str() {
        "totp" => OtpKind::Totp,
        "hotp" => OtpKind::Hotp,
        _ => return Err(format!("Unsupported OTP type: {kind_str}")),
    };

    let (raw_label, query_str) = after_kind
        .split_once('?')
        .ok_or_else(|| "Missing query parameters in otpauth:// URI".to_string())?;

    let decoded_label = percent_decode(raw_label);
    let (mut issuer, account_name) = if let Some((iss, acc)) = decoded_label.split_once(':') {
        (iss.trim().to_string(), acc.trim().to_string())
    } else {
        (String::new(), decoded_label.trim().to_string())
    };

    let mut secret = String::new();
    let mut algorithm = OtpAlgorithm::Sha1;
    let mut digits = 6u32;
    let mut period = 30u64;
    let mut counter = 0u64;

    for pair in query_str.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        let val = percent_decode(v);
        match k.to_ascii_lowercase().as_str() {
            "secret" => secret = normalize_base32_secret(&val)?,
            "issuer" if !val.trim().is_empty() => issuer = val.trim().to_string(),
            "algorithm" => {
                algorithm = match val.to_ascii_uppercase().as_str() {
                    "SHA1" => OtpAlgorithm::Sha1,
                    "SHA256" => OtpAlgorithm::Sha256,
                    "SHA512" => OtpAlgorithm::Sha512,
                    other => return Err(format!("Unsupported algorithm: {other}")),
                };
            }
            "digits" => {
                digits = val
                    .parse::<u32>()
                    .map_err(|_| "Invalid digits parameter".to_string())?
                    .clamp(6, 8);
            }
            "period" => {
                period = val
                    .parse::<u64>()
                    .map_err(|_| "Invalid period parameter".to_string())?
                    .max(1);
            }
            "counter" => {
                counter = val
                    .parse::<u64>()
                    .map_err(|_| "Invalid counter parameter".to_string())?;
            }
            _ => {}
        }
    }

    if secret.is_empty() {
        return Err("Missing Base32 secret in otpauth:// URI".to_string());
    }

    Ok(OtpAccount {
        id: 0,
        issuer,
        account_name: if account_name.is_empty() {
            "Account".to_string()
        } else {
            account_name
        },
        secret,
        kind,
        algorithm,
        digits,
        period,
        counter,
    })
}

pub fn build_otpauth_uri(account: &OtpAccount) -> String {
    let kind = match account.kind {
        OtpKind::Totp => "totp",
        OtpKind::Hotp => "hotp",
    };
    let label = if account.issuer.is_empty() {
        percent_encode(&account.account_name)
    } else {
        format!(
            "{}:{}",
            percent_encode(&account.issuer),
            percent_encode(&account.account_name)
        )
    };

    let mut uri = format!(
        "otpauth://{kind}/{label}?secret={}",
        percent_encode(&account.secret)
    );
    if !account.issuer.is_empty() {
        uri.push_str(&format!("&issuer={}", percent_encode(&account.issuer)));
    }
    uri.push_str(&format!("&algorithm={}", account.algorithm.as_str()));
    uri.push_str(&format!("&digits={}", account.digits));
    match account.kind {
        OtpKind::Totp => uri.push_str(&format!("&period={}", account.period)),
        OtpKind::Hotp => uri.push_str(&format!("&counter={}", account.counter)),
    }
    uri
}

#[derive(Serialize, Deserialize)]
struct PersistedAccounts {
    accounts: Vec<OtpAccount>,
}

type Subscriber = Box<dyn Fn()>;

struct StoreInner {
    path: PathBuf,
    accounts: Vec<OtpAccount>,
    next_id: u64,
    subscribers: Vec<Subscriber>,
    writer_tx: mpsc::Sender<(PathBuf, String)>,
}

#[derive(Clone)]
pub struct AuthenticatorStore {
    inner: Rc<RefCell<StoreInner>>,
}

impl AuthenticatorStore {
    pub fn load_default() -> Self {
        let path = default_config_path();
        let accounts = load_accounts_from_path(&path);
        let next_id = accounts.iter().map(|a| a.id).max().unwrap_or(0) + 1;
        let (writer_tx, writer_rx) = mpsc::channel::<(PathBuf, String)>();
        thread::spawn(move || {
            while let Ok((p, json)) = writer_rx.recv() {
                if let Err(err) = crate::bg::run_isolated(|| write_accounts_json(&p, &json)) {
                    eprintln!("Authenticator background save error: {err}");
                }
            }
        });
        Self {
            inner: Rc::new(RefCell::new(StoreInner {
                path,
                accounts,
                next_id,
                subscribers: Vec::new(),
                writer_tx,
            })),
        }
    }

    pub fn subscribe<F: Fn() + 'static>(&self, f: F) {
        self.inner.borrow_mut().subscribers.push(Box::new(f));
    }

    fn emit(&self) {
        let count = self.inner.borrow().subscribers.len();
        for i in 0..count {
            let ptr: *const dyn Fn() = {
                let inner = self.inner.borrow();
                &*inner.subscribers[i] as *const dyn Fn()
            };
            unsafe { (&*ptr)() };
        }
    }

    pub fn accounts(&self) -> Vec<OtpAccount> {
        self.inner.borrow().accounts.clone()
    }

    pub fn add_account(&self, mut account: OtpAccount) -> Result<OtpAccount, String> {
        account.secret = normalize_base32_secret(&account.secret)?;
        account.digits = account.digits.clamp(6, 8);
        account.period = account.period.max(1);
        if account.account_name.trim().is_empty() {
            account.account_name = "Account".to_string();
        }
        {
            let mut inner = self.inner.borrow_mut();
            account.id = inner.next_id;
            inner.next_id += 1;
            inner.accounts.push(account.clone());
            enqueue_save(&inner.writer_tx, &inner.path, &inner.accounts)?;
        }
        self.emit();
        Ok(account)
    }

    pub fn add_from_uri(&self, uri: &str) -> Result<OtpAccount, String> {
        let parsed = parse_otpauth_uri(uri)?;
        self.add_account(parsed)
    }

    pub fn increment_hotp(&self, id: u64) -> Result<(), String> {
        {
            let mut inner = self.inner.borrow_mut();
            if let Some(acc) = inner.accounts.iter_mut().find(|a| a.id == id) {
                acc.counter = acc.counter.saturating_add(1);
            }
            enqueue_save(&inner.writer_tx, &inner.path, &inner.accounts)?;
        }
        self.emit();
        Ok(())
    }

    pub fn delete_account(&self, id: u64) -> Result<(), String> {
        {
            let mut inner = self.inner.borrow_mut();
            inner.accounts.retain(|a| a.id != id);
            enqueue_save(&inner.writer_tx, &inner.path, &inner.accounts)?;
        }
        self.emit();
        Ok(())
    }
}

fn default_config_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .or_else(|| std::env::var_os("APPDATA"))
        .or_else(|| std::env::var_os("LOCALAPPDATA"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("aurora-toolbox").join("authenticator.json")
}

fn load_accounts_from_path(path: &PathBuf) -> Vec<OtpAccount> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str::<PersistedAccounts>(&raw)
        .map(|p| p.accounts)
        .unwrap_or_default()
}

fn enqueue_save(
    tx: &mpsc::Sender<(PathBuf, String)>,
    path: &Path,
    accounts: &[OtpAccount],
) -> Result<(), String> {
    let json = serde_json::to_string_pretty(&PersistedAccounts {
        accounts: accounts.to_vec(),
    })
    .map_err(|e| format!("Failed to serialize accounts: {e}"))?;
    tx.send((path.to_path_buf(), json))
        .map_err(|_| "Background storage thread unavailable".to_string())
}

fn write_accounts_json(path: &PathBuf, json: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create config dir: {e}"))?;
    }
    fs::write(path, json).map_err(|e| format!("Failed to save accounts: {e}"))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_rfc4226_hotp_vectors() {
        let secret = b"12345678901234567890";
        let expected = [
            "755224", "287082", "359152", "969429", "338314", "254676", "287922", "162583",
            "399871", "520489",
        ];
        for (counter, exp) in expected.iter().enumerate() {
            let code = generate_hotp(secret, counter as u64, 6, OtpAlgorithm::Sha1);
            assert_eq!(&code, exp, "counter {counter}");
        }
    }

    #[test]
    fn matches_rfc6238_totp_vectors_at_59s() {
        // Test vectors at T=59s (step = 1), 8 digits
        let secret_sha1 = b"12345678901234567890";
        let secret_sha256 = b"12345678901234567890123456789012";
        let secret_sha512 = b"1234567890123456789012345678901234567890123456789012345678901234";

        assert_eq!(
            generate_hotp(secret_sha1, 1, 8, OtpAlgorithm::Sha1),
            "94287082"
        );
        assert_eq!(
            generate_hotp(secret_sha256, 1, 8, OtpAlgorithm::Sha256),
            "46119246"
        );
        assert_eq!(
            generate_hotp(secret_sha512, 1, 8, OtpAlgorithm::Sha512),
            "90693936"
        );
    }

    #[test]
    fn round_trips_otpauth_uris() {
        let totp_uri = "otpauth://totp/Aurora%20Cloud:alice%40example.com?secret=jbsw%20y3dp-ehpk%203pxp&issuer=Aurora%20Cloud&algorithm=SHA256&digits=8&period=30";
        let parsed = parse_otpauth_uri(totp_uri).expect("parse totp");
        assert_eq!(parsed.kind, OtpKind::Totp);
        assert_eq!(parsed.issuer, "Aurora Cloud");
        assert_eq!(parsed.account_name, "alice@example.com");
        assert_eq!(parsed.secret, "JBSWY3DPEHPK3PXP");
        assert_eq!(parsed.algorithm, OtpAlgorithm::Sha256);
        assert_eq!(parsed.digits, 8);
        assert_eq!(parsed.period, 30);

        let rebuilt = build_otpauth_uri(&parsed);
        let reparsed = parse_otpauth_uri(&rebuilt).expect("reparse");
        assert_eq!(reparsed, parsed);

        let hotp_uri =
            "otpauth://hotp/Test:bob?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&counter=7";
        let hotp = parse_otpauth_uri(hotp_uri).expect("parse hotp");
        assert_eq!(hotp.kind, OtpKind::Hotp);
        assert_eq!(hotp.counter, 7);
    }

    #[test]
    fn normalizes_base32_and_formats_codes() {
        assert_eq!(
            normalize_base32_secret(" jbsw y3dp-ehpk 3pxp== ").unwrap(),
            "JBSWY3DPEHPK3PXP"
        );
        assert!(normalize_base32_secret("not-valid-1!").is_err());
        assert_eq!(format_otp_code("123456"), "123 456");
        assert_eq!(format_otp_code("12345678"), "1234 5678");
    }
}
