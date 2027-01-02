//! The browser of the Browser (Playwright) server, and App Toolchest's own
//! certificate authority.
//!
//! An agent opens the previews of the apps it makes, which App Toolchest
//! serves under the authority a person already accepted ([`super::own_ca`]).
//! Chromium knows nothing of that, so it is given a store of its own that
//! trusts that authority too. Every check stays on: names, dates and
//! signatures are verified as for any site.
//!
//! On Linux, Chromium reads the authorities a person added from an NSS store,
//! `.pki/nssdb/cert9.db` in the home folder, which is a SQLite file. The
//! browser gets a home folder inside the server's, whose store starts as a
//! copy of the person's. Theirs is never written to. On macOS and Windows
//! Chromium reads the system's store, which is theirs to change.

use std::path::{Path, PathBuf};

use rusqlite::types::ToSql;
use rusqlite::{Connection, OpenFlags};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::CertificateDer;
use sha2::Digest;

/// The catalog entry whose browser this is for.
pub const BROWSER_ENTRY: &str = "playwright";

const LABEL: &str = "App Toolchest (Haruspex)";

/// The columns written here, by NSS's names: `a` and the PKCS #11 attribute.
/// NSS adds the others it knows.
const COLUMNS: [&str; 23] = [
    "a0",
    "a1",
    "a2",
    "a3",
    "a11",
    "a80",
    "a81",
    "a82",
    "a8c",
    "a101",
    "a102",
    "a170",
    "a62c",
    "a62d",
    "a62e",
    "a62f",
    "a635",
    "ace536358",
    "ace536359",
    "ace53635a",
    "ace53635b",
    "ace536360",
    "ace5363b4",
];

/// Make a home folder in `dir` whose store trusts `pem` beside what the
/// person's store, in `user_home`, trusts. The folder, for `HOME`.
pub fn home_for(dir: &Path, pem: &str, user_home: Option<&Path>) -> Result<PathBuf, String> {
    let ca = CertificateDer::from_pem_slice(pem.as_bytes())
        .map_err(|_| "App Toolchest's certificate can't be read".to_string())?;
    let home = dir.join("browser-home");
    let store = home.join(".pki").join("nssdb");
    let io = |e: std::io::Error| format!("could not write {}: {e}", store.display());
    std::fs::create_dir_all(&store).map_err(io)?;
    // NSS makes the last two again. It would hold the first to an older key file.
    for old in ["cert9.db", "key4.db", "pkcs11.txt"] {
        match std::fs::remove_file(store.join(old)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io(e)),
            _ => {}
        }
    }
    let file = store.join("cert9.db");
    if let Some(theirs) = user_home.and_then(store_in) {
        if let Err(e) = copy(&theirs, &file) {
            log::warn!("[mcp] the browser goes without the authorities you added: {e}");
            let _ = std::fs::remove_file(&file);
        }
    }
    add(&file, &ca).map_err(|e| format!("could not write {}: {e}", file.display()))?;
    Ok(home)
}

/// Where Chromium finds a person's store: the older place wins.
fn store_in(home: &Path) -> Option<PathBuf> {
    [".pki/nssdb", ".local/share/pki/nssdb"]
        .into_iter()
        .map(|d| home.join(d))
        .find(|d| d.is_dir())
        .map(|d| d.join("cert9.db"))
        .filter(|f| f.is_file())
}

/// A consistent copy, also while a browser has `from` open.
fn copy(from: &Path, to: &Path) -> rusqlite::Result<()> {
    let from = Connection::open_with_flags(from, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    from.execute("VACUUM INTO ?1", [to.to_string_lossy()])?;
    Ok(())
}

fn add(file: &Path, ca: &[u8]) -> Result<(), String> {
    let names = Names::of(ca).ok_or("the certificate can't be read")?;
    let mut db = Connection::open(file).map_err(|e| e.to_string())?;
    write(&mut db, ca, &names).map_err(|e| e.to_string())
}

fn write(db: &mut Connection, ca: &[u8], names: &Names) -> rusqlite::Result<()> {
    const YES: &[u8] = &[1];
    const NO: &[u8] = &[0];
    // What NSS stores for an attribute that is there and empty.
    const EMPTY: &[u8] = &[0xa5, 0x00, 0x5a];
    const CERTIFICATE: &[u8] = &[0, 0, 0, 1];

    let tx = db.transaction()?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS nssPublic (id PRIMARY KEY UNIQUE ON CONFLICT ABORT, a0)",
    )?;
    let have: Vec<String> = tx
        .prepare("SELECT name FROM pragma_table_info('nssPublic')")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for column in COLUMNS.iter().filter(|c| !have.iter().any(|h| h == *c)) {
        tx.execute_batch(&format!("ALTER TABLE nssPublic ADD COLUMN {column}"))?;
    }
    // Ours replaces what the person's store says of the same certificate.
    tx.execute(
        "DELETE FROM nssPublic WHERE a81 = ?1 AND a82 = ?2",
        [&names.issuer, &names.serial],
    )?;
    let sha1 = sha1::Sha1::digest(ca).to_vec();
    let sha256 = sha2::Sha256::digest(ca).to_vec();
    let shared: [(&str, &[u8]); 5] = [
        ("a1", YES),
        ("a2", NO),
        ("a81", &names.issuer),
        ("a82", &names.serial),
        ("a170", YES),
    ];
    let certificate: [(&str, &[u8]); 6] = [
        ("a0", CERTIFICATE),
        ("a3", LABEL.as_bytes()),
        ("a11", ca),
        ("a80", &[0, 0, 0, 0]),
        ("a101", &names.subject),
        ("a102", &sha1),
    ];
    // Trusted to name servers, and nothing else, as NSS 3.120 writes it and
    // as 3.98 did: each reads its own.
    let trust: [(&str, &[u8]); 8] = [
        ("a0", &[0, 0, 0, 0x0b]),
        ("a3", EMPTY),
        ("a8c", &[0, 0, 0x02, 0x50]),
        ("a62c", &[0, 0, 0, 2]),
        ("a62d", &[0, 0, 0, 4]),
        ("a62e", &[0, 0, 0, 4]),
        ("a62f", &[0, 0, 0, 4]),
        ("a635", &sha256),
    ];
    let older_trust: [(&str, &[u8]); 8] = [
        ("a0", &[0xce, 0x53, 0x43, 0x53]),
        ("a3", EMPTY),
        ("ace536358", &[0xce, 0x53, 0x43, 0x52]),
        ("ace536359", &[0xce, 0x53, 0x43, 0x5b]),
        ("ace53635a", &[0xce, 0x53, 0x43, 0x53]),
        ("ace53635b", &[0xce, 0x53, 0x43, 0x53]),
        ("ace536360", NO),
        ("ace5363b4", &sha1),
    ];
    for row in [&certificate[..], &trust, &older_trust] {
        let id: i64 = tx.query_row("SELECT coalesce(max(id), 0) + 1 FROM nssPublic", [], |r| {
            r.get(0)
        })?;
        let (names, values): (Vec<&str>, Vec<&[u8]>) = shared.iter().chain(row).copied().unzip();
        let marks = ", ?".repeat(values.len());
        let sql = format!(
            "INSERT INTO nssPublic (id, {}) VALUES (?{marks})",
            names.join(", ")
        );
        let mut all: Vec<&dyn ToSql> = vec![&id];
        all.extend(values.iter().map(|v| v as &dyn ToSql));
        tx.execute(&sql, &all[..])?;
    }
    tx.commit()
}

/// The parts of a certificate NSS finds it by, each with its DER header.
struct Names {
    serial: Vec<u8>,
    issuer: Vec<u8>,
    subject: Vec<u8>,
}

impl Names {
    fn of(certificate: &[u8]) -> Option<Self> {
        let (_, certificate, _) = der(certificate)?;
        let (_, mut rest, _) = der(certificate)?;
        let mut next = || {
            let (whole, _, after) = der(rest)?;
            rest = after;
            Some(whole.to_vec())
        };
        // [0] version, which every authority's certificate has.
        next().filter(|v| v[0] == 0xa0)?;
        let serial = next()?;
        let _signature = next()?;
        let issuer = next()?;
        let _validity = next()?;
        let subject = next()?;
        Some(Self {
            serial,
            issuer,
            subject,
        })
    }
}

/// The first DER value of `data`: all of it, its contents, and what follows.
fn der(data: &[u8]) -> Option<(&[u8], &[u8], &[u8])> {
    let first = usize::from(*data.get(1)?);
    let (header, length) = match first {
        0..=0x7f => (2, first),
        0x81..=0x84 => {
            let bytes = data.get(2..2 + (first - 0x80))?;
            let length = bytes.iter().fold(0, |n, b| (n << 8) | usize::from(*b));
            (2 + bytes.len(), length)
        }
        _ => return None,
    };
    let end = header.checked_add(length)?;
    Some((data.get(..end)?, data.get(header..end)?, data.get(end..)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_toolchest::test_support::Authority;

    fn rows(home: &Path) -> Vec<(Vec<u8>, Option<Vec<u8>>)> {
        let db = Connection::open(home.join(".pki/nssdb/cert9.db")).unwrap();
        let mut all = db
            .prepare("SELECT a0, a11 FROM nssPublic ORDER BY id")
            .unwrap();
        let rows = all.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        rows.map(Result::unwrap).collect()
    }

    fn der_of(pem: &str) -> Vec<u8> {
        CertificateDer::from_pem_slice(pem.as_bytes())
            .unwrap()
            .to_vec()
    }

    #[test]
    fn the_store_holds_the_authority_once_however_often_it_is_made() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (Authority::new().pem(), Authority::new().pem());
        home_for(dir.path(), &old, None).unwrap();
        home_for(dir.path(), &new, None).unwrap();
        let home = home_for(dir.path(), &new, None).unwrap();
        assert!(home.starts_with(dir.path()));
        let rows = rows(&home);
        assert_eq!(rows.len(), 3, "the certificate, and its trust twice");
        assert_eq!(rows[0], (vec![0, 0, 0, 1], Some(der_of(&new))));
    }

    #[test]
    fn what_the_person_trusts_is_kept_and_their_store_is_left_alone() {
        let (dir, user) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (theirs, ours) = (Authority::new().pem(), Authority::new().pem());
        // A store of theirs, made the same way.
        let made = home_for(user.path(), &theirs, None).unwrap();
        let file = made.join(".pki/nssdb/cert9.db");
        let before = std::fs::read(&file).unwrap();
        let home = home_for(dir.path(), &ours, Some(&made)).unwrap();
        let held: Vec<_> = rows(&home).into_iter().filter_map(|r| r.1).collect();
        assert_eq!(held, [der_of(&theirs), der_of(&ours)]);
        assert_eq!(std::fs::read(&file).unwrap(), before);

        // One that isn't a store is passed over.
        std::fs::write(&file, "not a database").unwrap();
        let home = home_for(dir.path(), &ours, Some(&made)).unwrap();
        assert_eq!(rows(&home).len(), 3);
    }

    #[test]
    fn a_certificate_that_is_cut_short_is_refused() {
        let whole = der_of(&Authority::new().pem());
        assert!(Names::of(&whole).is_some());
        for end in 0..whole.len() {
            assert!(Names::of(&whole[..end]).is_none(), "{end}");
        }
        let dir = tempfile::tempdir().unwrap();
        assert!(home_for(dir.path(), "nonsense", None).is_err());
    }
}
