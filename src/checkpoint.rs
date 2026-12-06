//! Контрольні точки: перед першою зміною файлу в ході агента зберігаємо його оригінал.
//! «Відкотити» повертає файли (і видаляє створені агентом) до стану перед ходом.
//! Зміни через bash сюди не потрапляють — лише write/edit.
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Більші файли не копіюємо (бінарники, дампи) — щоб не роздувати диск.
const MAX_SNAPSHOT: u64 = 20 * 1024 * 1024;

#[derive(Serialize, Deserialize, Default)]
struct Manifest {
    files: Vec<Entry>,
}

#[derive(Serialize, Deserialize, Clone)]
struct Entry {
    /// Абсолютний шлях файлу.
    path: String,
    /// Ім'я копії оригіналу; None — файлу не було (агент його створив).
    blob: Option<String>,
}

/// Папка контрольних точок сесії.
pub fn session_dir(session_id: u32) -> PathBuf {
    crate::config::data_dir().join("checkpoints").join(session_id.to_string())
}

/// Папка конкретного ходу.
pub fn turn_dir(session_id: u32, cp: u64) -> PathBuf {
    session_dir(session_id).join(cp.to_string())
}

fn manifest_path(dir: &Path) -> PathBuf {
    dir.join("manifest.json")
}

fn load(dir: &Path) -> Manifest {
    fs::read_to_string(manifest_path(dir)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Нормалізований ключ шляху: без `.`-сегментів, на Windows — без різниці в регістрі й слешах.
fn norm(path: &str) -> String {
    let p: PathBuf = Path::new(path).components().filter(|c| !matches!(c, std::path::Component::CurDir)).collect();
    let s = p.to_string_lossy().to_string();
    if cfg!(windows) {
        s.replace('/', "\\").to_lowercase()
    } else {
        s
    }
}

/// Запам'ятати оригінал `file` (лише перший раз за хід). Помилки не зупиняють тул.
pub fn snapshot(dir: &Path, file: &Path) {
    let key = file.to_string_lossy().to_string();
    let mut m = load(dir);
    let nk = norm(&key);
    if m.files.iter().any(|e| norm(&e.path) == nk) {
        return;
    }
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    let blob = match fs::metadata(file) {
        Ok(md) if md.len() > MAX_SNAPSHOT => return,
        Ok(_) => {
            let name = format!("{}.bin", m.files.len());
            if fs::copy(file, dir.join(&name)).is_err() {
                return;
            }
            Some(name)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        // файл є, але прочитати не вдалося — не записуємо, інакше відкат його видалить
        Err(_) => return,
    };
    m.files.push(Entry { path: key, blob });
    if let Ok(t) = serde_json::to_string(&m) {
        let _ = fs::write(manifest_path(dir), t);
    }
}

/// Скільки файлів змінено в цьому ході.
pub fn count(dir: &Path) -> usize {
    load(dir).files.len()
}

/// Відновити файли ходу. Повертає список відновлених шляхів.
/// Невдалі записи (файл зайнятий редактором тощо) лишаються в маніфесті разом з копіями — їх можна відкотити ще раз.
pub fn restore(dir: &Path) -> Vec<String> {
    let m = load(dir);
    let mut done = Vec::new();
    let mut failed = Vec::new();
    // від найновішого до найстарішого: найраніший оригінал записується останнім
    for e in m.files.iter().rev() {
        let p = Path::new(&e.path);
        let ok = match &e.blob {
            Some(b) => fs::copy(dir.join(b), p).is_ok(),
            None => !p.exists() || fs::remove_file(p).is_ok(),
        };
        if ok {
            done.push(e.path.clone());
        } else {
            failed.push(e.clone());
        }
    }
    if failed.is_empty() {
        let _ = fs::remove_dir_all(dir);
    } else {
        failed.reverse();
        for e in m.files.iter().filter(|e| !failed.iter().any(|f| f.path == e.path)) {
            if let Some(b) = &e.blob {
                let _ = fs::remove_file(dir.join(b));
            }
        }
        if let Ok(t) = serde_json::to_string(&Manifest { files: failed }) {
            let _ = fs::write(manifest_path(dir), t);
        }
    }
    done
}

/// Відкотити кілька ходів: від найновішого до найстарішого, тож у файлах лишається найраніший оригінал.
pub fn restore_many(session_id: u32, mut cps: Vec<u64>) -> Vec<String> {
    cps.sort_unstable_by(|a, b| b.cmp(a));
    let mut all: Vec<String> = Vec::new();
    for cp in cps {
        for p in restore(&turn_dir(session_id, cp)) {
            if !all.contains(&p) {
                all.push(p);
            }
        }
    }
    all
}

/// Видалити всі контрольні точки сесії.
pub fn remove_session(session_id: u32) {
    let _ = fs::remove_dir_all(session_dir(session_id));
}

/// Прибрати точки, на які вже не посилається жодне повідомлення (після «Редагувати», стиснення).
pub fn prune(session_id: u32, keep: &[u64]) {
    let Ok(rd) = fs::read_dir(session_dir(session_id)) else { return };
    for e in rd.flatten() {
        let id: Option<u64> = e.file_name().to_str().and_then(|s| s.parse().ok());
        if id.map_or(true, |id| !keep.contains(&id)) {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_and_restore_roundtrip() {
        let base = std::env::temp_dir().join("mk_cp_test");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let a = base.join("a.txt");
        let b = base.join("new.txt");
        fs::write(&a, "original").unwrap();
        let t1 = base.join("cp1");
        let t2 = base.join("cp2");
        // хід 1: змінив a і створив b; хід 2: знову змінив a
        snapshot(&t1, &a);
        snapshot(&t1, &b);
        fs::write(&a, "v1").unwrap();
        fs::write(&b, "created").unwrap();
        snapshot(&t1, &a); // повторно — не перезаписує оригінал
        snapshot(&t2, &a);
        fs::write(&a, "v2").unwrap();
        assert_eq!(count(&t1), 2);
        restore(&t2);
        assert_eq!(fs::read_to_string(&a).unwrap(), "v1");
        restore(&t1);
        assert_eq!(fs::read_to_string(&a).unwrap(), "original");
        assert!(!b.exists());
        assert!(!t1.exists());
    }

    #[test]
    fn path_aliases_restore_earliest_original() {
        let root = std::env::temp_dir().join(format!("dmk-cp-alias-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let cp = root.join("cp");
        let f = root.join("a.txt");
        fs::write(&f, "v0").unwrap();
        snapshot(&cp, &f);
        fs::write(&f, "v1").unwrap();
        // той самий файл іншим записом шляху не має перезаписати оригінал
        snapshot(&cp, &root.join(".").join("a.txt"));
        fs::write(&f, "v2").unwrap();
        assert_eq!(count(&cp), 1);
        restore(&cp);
        assert_eq!(fs::read_to_string(&f).unwrap(), "v0");
        let _ = fs::remove_dir_all(&root);
    }
}
