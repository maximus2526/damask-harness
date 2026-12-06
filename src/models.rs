//! Менеджер моделей Damask Engine: маніфест підтримуваних моделей (`models.json` у теці рушія,
//! інакше з GitHub, інакше вбудований), перевірка завантаженого, завантаження з докачкою, видалення,
//! встановлення самого рушія (git clone + exe з релізу).
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Вбудована копія маніфесту — на випадок, коли рушія ще нема і GitHub недоступний.
pub const BUILTIN: &str = include_str!("../assets/damask-models.json");
pub const MANIFEST_URL: &str = "https://raw.githubusercontent.com/maximus2526/Damask/main/models.json";

#[derive(Deserialize, Clone, Debug)]
pub struct Manifest {
    #[serde(default)]
    pub schema: u32,
    pub engine: EngineInfo,
    #[serde(default)]
    pub model_dirs: Vec<String>,
    pub models: Vec<ModelEntry>,
}

#[derive(Deserialize, Clone, Debug)]
pub struct EngineInfo {
    pub name: String,
    #[serde(default)]
    pub name_uk: String,
    pub repo: String,
    #[serde(default)]
    pub exe_url: String,
    #[serde(default)]
    pub exe_path: String,
    #[serde(default)]
    pub start: String,
    #[serde(default)]
    pub stop: String,
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct ModelEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub name_uk: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub note_uk: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub recommended: bool,
    #[serde(default)]
    pub uncensored: bool,
    pub dir: String,
    #[serde(default)]
    pub presets: Vec<String>,
    pub files: Vec<FileEntry>,
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct FileEntry {
    pub name: String,
    pub size: u64,
    pub url: String,
}

impl ModelEntry {
    pub fn total(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
    pub fn is_addon(&self) -> bool {
        self.kind == "addon"
    }
    /// Name in the current UI language (`name_uk` when Ukrainian and present).
    pub fn display_name(&self) -> &str {
        if crate::i18n::is_uk() && !self.name_uk.is_empty() {
            &self.name_uk
        } else {
            &self.name
        }
    }
    /// Note in the current UI language (`note_uk` when Ukrainian and present).
    pub fn display_note(&self) -> &str {
        if crate::i18n::is_uk() && !self.note_uk.is_empty() {
            &self.note_uk
        } else {
            &self.note
        }
    }
}

impl EngineInfo {
    /// Name in the current UI language (`name_uk` when Ukrainian and present).
    pub fn display_name(&self) -> &str {
        if crate::i18n::is_uk() && !self.name_uk.is_empty() {
            &self.name_uk
        } else {
            &self.name
        }
    }
}

pub fn parse(text: &str) -> Result<Manifest, String> {
    let m: Manifest = serde_json::from_str(crate::config::strip_bom(text)).map_err(|e| e.to_string())?;
    let mut m = m;
    // шляхи з маніфесту (він з мережі чи з теки рушія) мають лишатися всередині теки моделей / рушія
    for p in [&m.engine.exe_path, &m.engine.start, &m.engine.stop] {
        if !p.is_empty() && !inner_path(p) {
            return Err(lf!("unsafe engine path in the manifest: {p}", "небезпечний шлях рушія в маніфесті: {p}"));
        }
    }
    m.models.retain(|e| inner_path(&e.dir) && e.files.iter().all(|f| inner_path(&f.name)));
    if m.models.is_empty() {
        return Err(l!("the manifest has no models", "у маніфесті нема моделей").into());
    }
    Ok(m)
}

/// Відносний шлях без «..», кореня й диска (`qwen4-abliterated\UD-IQ4_XS`, `bin/strata-poly.exe`).
fn inner_path(p: &str) -> bool {
    use std::path::Component;
    let comps: Vec<Component> = Path::new(p).components().collect();
    !comps.is_empty() && !p.contains(':') && comps.iter().all(|c| matches!(c, Component::Normal(_)))
}

/// Звідки взято маніфест (для підпису в UI).
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Engine(PathBuf),
    GitHub,
    Builtin,
}

/// Маніфест: з теки рушія → з GitHub → вбудований.
pub fn load(engine_root: Option<&Path>) -> (Manifest, Source) {
    if let Some(root) = engine_root {
        let p = root.join("models.json");
        if let Some(m) = fs::read_to_string(&p).ok().and_then(|t| parse(&t).ok()) {
            return (m, Source::Engine(p));
        }
    }
    let net = ureq::AgentBuilder::new().timeout(Duration::from_secs(6)).build().get(MANIFEST_URL).call().ok().and_then(|r| r.into_string().ok()).and_then(|t| parse(&t).ok());
    if let Some(m) = net {
        return (m, Source::GitHub);
    }
    (parse(BUILTIN).expect("вбудований маніфест"), Source::Builtin)
}

/// Теки, де рушій шукає моделі (відносні — від теки рушія).
pub fn model_roots(m: &Manifest, engine_root: Option<&Path>) -> Vec<PathBuf> {
    m.model_dirs
        .iter()
        .filter_map(|d| {
            let p = PathBuf::from(d);
            if p.is_absolute() {
                Some(p)
            } else {
                engine_root.map(|r| r.join(p))
            }
        })
        .collect()
}

/// Куди качати нові моделі: перша наявна тека зі списку, інакше `<рушій>\models`, інакше перша зі списку.
pub fn download_root(m: &Manifest, engine_root: Option<&Path>) -> PathBuf {
    let roots = model_roots(m, engine_root);
    roots
        .iter()
        .find(|p| p.is_dir())
        .cloned()
        .or_else(|| engine_root.map(|r| r.join("models")))
        .or_else(|| roots.first().cloned())
        .unwrap_or_else(|| PathBuf::from("models"))
}

/// Стан моделі на диску.
#[derive(Clone, Debug, PartialEq)]
pub enum Disk {
    /// Усі файли на місці (тека, де знайдено).
    Installed(PathBuf),
    /// Є недокачані частини: (тека, байтів уже є).
    Partial(PathBuf, u64),
    Missing,
}

fn part_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

pub fn disk_state(e: &ModelEntry, roots: &[PathBuf]) -> Disk {
    let complete = |dir: &Path| e.files.iter().all(|f| fs::metadata(dir.join(&f.name)).map(|md| md.len() == f.size).unwrap_or(false));
    for r in roots {
        let dir = r.join(&e.dir);
        if complete(&dir) {
            return Disk::Installed(dir);
        }
    }
    // скачане вручну чи іншим інструментом у сусідню теку (напр. mmproj поруч з abliterated) — теж рахується
    for r in roots {
        let Ok(rd) = fs::read_dir(r) else { continue };
        for d in rd.flatten() {
            let dir = d.path();
            if dir.is_dir() && complete(&dir) {
                return Disk::Installed(dir);
            }
        }
    }
    for r in roots {
        let dir = r.join(&e.dir);
        let have: u64 = e
            .files
            .iter()
            .map(|f| {
                let full = fs::metadata(dir.join(&f.name)).ok().filter(|md| md.len() == f.size).map(|md| md.len());
                full.or_else(|| fs::metadata(part_path(&dir.join(&f.name))).ok().map(|md| md.len())).unwrap_or(0)
            })
            .sum();
        if have > 0 {
            return Disk::Partial(dir, have);
        }
    }
    Disk::Missing
}

/// Видалити файли моделі (і недокачані частини); теку — лише якщо вона спорожніла.
pub fn delete(e: &ModelEntry, dir: &Path) -> Result<u64, String> {
    let mut freed = 0;
    for f in &e.files {
        for p in [dir.join(&f.name), part_path(&dir.join(&f.name))] {
            if let Ok(md) = fs::metadata(&p) {
                fs::remove_file(&p).map_err(|err| format!("{}: {err}", p.display()))?;
                freed += md.len();
            }
        }
    }
    let _ = fs::remove_dir(dir);
    // лише коли модель лежить у своїй теці `<корінь>\<a>\<b>`; знайдена в сусідній теці (`<корінь>\<x>`)
    // має батьком саму теку моделей — її не чіпаємо
    let nested = e.dir.contains(['\\', '/']) && dir.ends_with(Path::new(&e.dir));
    if let Some(parent) = dir.parent().filter(|_| nested) {
        // «qwen4-abliterated\UD-IQ4_XS» — прибрати й порожню батьківську теку (але не саму теку моделей)
        if fs::read_dir(parent).map(|mut d| d.next().is_none()).unwrap_or(false) {
            let _ = fs::remove_dir(parent);
        }
    }
    Ok(freed)
}

/// Прогрес фонової задачі (завантаження моделі або встановлення рушія).
#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
    /// Байт/с (згладжено).
    pub speed: f64,
    pub stage: String,
    pub error: Option<String>,
    pub finished: bool,
}

#[derive(Clone)]
pub struct Job {
    pub progress: Arc<Mutex<Progress>>,
    pub cancel: Arc<AtomicBool>,
    /// Тека моделей, у яку качає задача (для «Докачати» після помилки); для рушія — тека встановлення.
    pub root: PathBuf,
}

impl Job {
    fn new(total: u64, stage: &str, root: &Path) -> Job {
        Job { progress: Arc::new(Mutex::new(Progress { total, stage: stage.into(), ..Default::default() })), cancel: Arc::new(AtomicBool::new(false)), root: root.to_path_buf() }
    }
    pub fn snap(&self) -> Progress {
        self.progress.lock().map(|p| p.clone()).unwrap_or_default()
    }
    fn set(&self, f: impl FnOnce(&mut Progress)) {
        if let Ok(mut p) = self.progress.lock() {
            f(&mut p);
        }
    }
}

fn http() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(15)).timeout_read(Duration::from_secs(60)).redirects(8).build()
}

/// Завантажити один файл з докачкою (`.part` + Range). `base` — уже завантажені байти інших файлів задачі.
fn fetch(url: &str, dest: &Path, size: u64, job: &Job, base: u64) -> Result<(), String> {
    if fs::metadata(dest).map(|m| size > 0 && m.len() == size).unwrap_or(false) {
        job.set(|p| p.done = base + size);
        return Ok(());
    }
    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir).map_err(|e| lf!("could not create {}: {e}", "не вдалося створити {}: {e}", dir.display()))?;
    }
    let part = part_path(dest);
    let mut have = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if size > 0 && have > size {
        have = 0;
    }
    // .part уже повний (скасовано після останнього шматка, rename не вдався, процес убито до rename):
    // запит «Range: bytes=<size>-» отримав би 416 і докачка ніколи б не завершилась
    if size > 0 && have == size {
        finish_part(&part, dest)?;
        job.set(|p| p.done = base + size);
        return Ok(());
    }
    let mut req = http().get(url);
    if have > 0 {
        req = req.set("Range", &format!("bytes={have}-"));
    }
    let resp = match req.call() {
        Ok(r) => r,
        // розмір невідомий (size = 0), а в .part уже весь файл: сервер каже «bytes */<have>»
        Err(ureq::Error::Status(416, r)) if size == 0 && have > 0 && range_total(r.header("Content-Range")) == Some(have) => {
            finish_part(&part, dest)?;
            job.set(|p| p.done = base + have);
            return Ok(());
        }
        Err(e) => return Err(lf!("download {}: {e}", "завантаження {}: {e}", dest.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default())),
    };
    // сервер ігнорує Range — починаємо з нуля
    if resp.status() != 206 {
        have = 0;
    }
    let mut out = fs::OpenOptions::new().create(true).write(true).append(have > 0).truncate(have == 0).open(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    let mut reader = resp.into_reader();
    let mut buf = vec![0u8; 1 << 20];
    let mut got = have;
    let (mut t0, mut b0) = (Instant::now(), got);
    loop {
        if job.cancel.load(Ordering::Relaxed) {
            let _ = out.flush();
            return Err(l!("cancelled", "скасовано").into());
        }
        let n = reader.read(&mut buf).map_err(|e| lf!("connection lost: {e} — click again to resume", "обрив з'єднання: {e} — натисни ще раз, щоб докачати"))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| lf!("disk write: {e}", "запис на диск: {e}"))?;
        got += n as u64;
        let dt = t0.elapsed().as_secs_f64();
        if dt >= 0.5 {
            let inst = (got - b0) as f64 / dt;
            job.set(|p| p.speed = if p.speed == 0.0 { inst } else { p.speed * 0.6 + inst * 0.4 });
            t0 = Instant::now();
            b0 = got;
        }
        job.set(|p| p.done = base + got);
    }
    out.flush().map_err(|e| e.to_string())?;
    drop(out);
    if size > 0 && got > size {
        // сервер віддав більше, ніж каже маніфест: докачка тут не допоможе (наступна спроба почне з нуля)
        return Err(lf!(
            "file is larger than the model list says ({got} > {size} bytes) — the list may be outdated: reload it",
            "файл більший, ніж у списку моделей ({got} > {size} байт) — список, мабуть, застарів: перечитай його"
        ));
    }
    if size > 0 && got != size {
        return Err(lf!("file is incomplete ({got} of {size} bytes) — click again to resume", "файл неповний ({got} з {size} байт) — натисни ще раз, щоб докачати"));
    }
    finish_part(&part, dest)
}

/// Перейменувати повний `.part` у сам файл.
fn finish_part(part: &Path, dest: &Path) -> Result<(), String> {
    fs::rename(part, dest).map_err(|e| format!("{}: {e}", dest.display()))
}

/// Повний розмір з `Content-Range` («bytes 0-9/100» або «bytes */100»).
fn range_total(h: Option<&str>) -> Option<u64> {
    h?.rsplit('/').next()?.trim().parse().ok()
}

/// Запустити завантаження моделі у фоні.
pub fn start_download(e: &ModelEntry, root: &Path) -> Job {
    let job = Job::new(e.total(), l!("downloading", "завантаження"), root);
    let (e, dir, j) = (e.clone(), root.join(&e.dir), job.clone());
    std::thread::spawn(move || {
        let mut base = 0;
        let mut res = Ok(());
        for f in &e.files {
            j.set(|p| p.stage = lf!("downloading {}", "завантаження {}", f.name));
            if let Err(err) = fetch(&f.url, &dir.join(&f.name), f.size, &j, base) {
                res = Err(err);
                break;
            }
            base += f.size;
        }
        j.set(|p| {
            p.finished = true;
            p.error = res.err();
            p.stage = if p.error.is_none() { l!("done", "готово").into() } else { l!("stopped", "зупинено").into() };
        });
    });
    job
}

/// Встановити рушій: git clone (або zip-архів, якщо git нема) + exe з релізу.
pub fn start_engine_install(info: &EngineInfo, target: &Path) -> Job {
    let job = Job::new(0, l!("cloning repository…", "клоную репозиторій…"), target);
    let (info, target, j) = (info.clone(), target.to_path_buf(), job.clone());
    std::thread::spawn(move || {
        let res = install_engine(&info, &target, &j);
        j.set(|p| {
            p.finished = true;
            p.error = res.err();
            p.stage = if p.error.is_none() { l!("installed", "встановлено").into() } else { l!("error", "помилка").into() };
        });
    });
    job
}

fn install_engine(info: &EngineInfo, target: &Path, job: &Job) -> Result<(), String> {
    let has_repo = target.join(".git").is_dir() || target.join(&info.start).is_file();
    if !has_repo {
        if target.exists() && fs::read_dir(target).map(|mut d| d.next().is_some()).unwrap_or(false) {
            return Err(lf!("folder {} is not empty — choose another one", "тека {} не порожня — вибери іншу", target.display()));
        }
        let mut cmd = std::process::Command::new("git");
        cmd.args(["clone", "--depth", "1", &info.repo]).arg(target).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(crate::tools::CREATE_NO_WINDOW);
        }
        let out = cmd.output().map_err(|e| lf!("git not found ({e}). Install Git for Windows and try again.", "git не знайдено ({e}). Встанови Git for Windows і спробуй ще раз."))?;
        if !out.status.success() {
            return Err(format!("git clone: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
    }
    if !info.exe_url.is_empty() && !info.exe_path.is_empty() {
        let exe = target.join(info.exe_path.replace('/', "\\"));
        if !exe.is_file() {
            job.set(|p| p.stage = l!("downloading strata-poly.exe…", "завантажую strata-poly.exe…").into());
            let size = http().head(&info.exe_url).call().ok().and_then(|r| r.header("Content-Length").and_then(|v| v.parse().ok())).unwrap_or(0);
            job.set(|p| p.total = size);
            fetch(&info.exe_url, &exe, size, job, 0)?;
        }
    }
    Ok(())
}

/// Чи встановлено рушій у теці: є скрипт старту.
pub fn engine_installed(info: &EngineInfo, root: &Path) -> bool {
    !info.start.is_empty() && root.join(&info.start).is_file()
}

/// Вільне місце на диску, де лежить `path` (або його найближчий наявний предок).
pub fn free_space(path: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
        }
        let existing = path.ancestors().find(|p| p.exists())?;
        let w: Vec<u16> = existing.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
        let mut avail = 0u64;
        let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(avail)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

/// Людський розмір.
pub fn fmt_size(b: u64) -> String {
    let g = b as f64 / 1_073_741_824.0;
    if g >= 1.0 {
        lf!("{g:.1} GB", "{g:.1} ГБ")
    } else {
        lf!("{:.0} MB", "{:.0} МБ", b as f64 / 1_048_576.0)
    }
}

/// Усі активні задачі менеджера (id моделі або "engine" → задача).
pub type Jobs = HashMap<String, Job>;

#[cfg(test)]
mod tests {
    #[test]
    fn finds_files_in_sibling_folder() {
        let root = std::env::temp_dir().join(format!("damask-sib-{}", std::process::id()));
        let other = root.join("qwen4-abliterated");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("mmproj.gguf"), b"12345").unwrap();
        let e = ModelEntry { dir: "qwen4-UD-IQ4_XS".into(), files: vec![FileEntry { name: "mmproj.gguf".into(), size: 5, ..Default::default() }], ..Default::default() };
        assert!(matches!(disk_state(&e, &[root.clone()]), Disk::Installed(d) if d == other));
        let _ = fs::remove_dir_all(&root);
    }

    use super::*;

    #[test]
    fn builtin_manifest_parses_and_detects_disk_state() {
        let m = parse(BUILTIN).unwrap();
        assert!(m.models.iter().any(|e| e.recommended));
        assert!(m.models.iter().any(|e| e.uncensored));
        assert!(m.models.iter().all(|e| e.files.iter().all(|f| f.url.starts_with("https://") && f.size > 0)));
        let root = std::env::temp_dir().join(format!("dmk-models-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let e = m.models.iter().find(|e| e.id == "qwen4-dflash2").unwrap().clone();
        let roots = vec![root.clone()];
        assert_eq!(disk_state(&e, &roots), Disk::Missing);
        let dir = root.join(&e.dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(part_path(&dir.join("model.safetensors")), vec![0u8; 10]).unwrap();
        assert_eq!(disk_state(&e, &roots), Disk::Partial(dir.clone(), 10));
        // «завантажені» файли потрібного розміру
        for f in &e.files {
            let file = fs::File::create(dir.join(&f.name)).unwrap();
            file.set_len(f.size).unwrap();
        }
        assert_eq!(disk_state(&e, &roots), Disk::Installed(dir.clone()));
        assert_eq!(delete(&e, &dir).unwrap(), e.total() + 10);
        assert!(!dir.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn complete_part_is_finished_without_request() {
        let root = std::env::temp_dir().join(format!("dmk-part-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let dest = root.join("f.bin");
        fs::write(part_path(&dest), b"0123456789").unwrap();
        let job = Job::new(10, "t", &root);
        // недосяжна адреса: будь-який запит дав би помилку
        fetch("http://127.0.0.1:9/f.bin", &dest, 10, &job, 5).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"0123456789");
        assert!(!part_path(&dest).exists());
        assert_eq!(job.snap().done, 15);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_content_range_total() {
        assert_eq!(range_total(Some("bytes */100")), Some(100));
        assert_eq!(range_total(Some("bytes 0-9/100")), Some(100));
        assert_eq!(range_total(Some("bytes 0-9/*")), None);
        assert_eq!(range_total(None), None);
    }

    #[test]
    fn manifest_paths_must_stay_inside() {
        let doc = |exe: &str, dirs: &[(&str, &str)]| {
            let models: Vec<String> = dirs.iter().enumerate().map(|(i, (d, n))| format!(r#"{{"id":"m{i}","name":"m","dir":{},"files":[{{"name":{},"size":1,"url":"https://x"}}]}}"#, serde_json::json!(d), serde_json::json!(n))).collect();
            format!(r#"{{"engine":{{"name":"E","repo":"r","exe_path":{},"start":"win\\start.cmd"}},"models":[{}]}}"#, serde_json::json!(exe), models.join(","))
        };
        let m = parse(&doc("bin/x.exe", &[("qwen4-abliterated\\UD-IQ4_XS", "a.gguf"), ("..\\..\\Windows", "a.gguf"), ("C:\\Users", "a.gguf"), ("ok", "..\\evil.dll"), ("ok", "\\abs.gguf"), ("", "a.gguf"), ("ok", "C:x")])).unwrap();
        assert_eq!(m.models.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["m0"]);
        assert!(parse(&doc("C:\\Windows\\x.exe", &[("ok", "a.gguf")])).is_err());
        assert!(parse(&doc("..\\x.exe", &[("ok", "a.gguf")])).is_err());
        assert!(parse(&doc("", &[("ok", "a.gguf")])).is_ok());
    }

    #[test]
    fn delete_from_sibling_folder_keeps_models_root() {
        let root = std::env::temp_dir().join(format!("dmk-del-sib-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let other = root.join("manual");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("w.gguf"), b"123").unwrap();
        let e = ModelEntry { dir: "qwen4-abliterated\\UD-IQ4_XS".into(), files: vec![FileEntry { name: "w.gguf".into(), size: 3, ..Default::default() }], ..Default::default() };
        let roots = vec![root.clone()];
        assert_eq!(disk_state(&e, &roots), Disk::Installed(other.clone()));
        assert_eq!(delete(&e, &other).unwrap(), 3);
        assert!(!other.exists());
        assert!(root.is_dir(), "the models folder itself must survive");
        // у своїй вкладеній теці — порожня батьківська тека прибирається
        let own = root.join("qwen4-abliterated").join("UD-IQ4_XS");
        fs::create_dir_all(&own).unwrap();
        fs::write(own.join("w.gguf"), b"123").unwrap();
        assert_eq!(delete(&e, &own).unwrap(), 3);
        assert!(!root.join("qwen4-abliterated").exists());
        assert!(root.is_dir());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn download_job_remembers_its_root() {
        let root = std::env::temp_dir().join(format!("dmk-jobroot-{}", std::process::id()));
        let e = ModelEntry { id: "x".into(), dir: "x".into(), ..Default::default() };
        let j = start_download(&e, &root);
        assert_eq!(j.root, root);
    }

    /// Мережевий тест (запуск: cargo test -- --ignored real_download): редирект HF і докачка з Range.
    #[test]
    #[ignore]
    fn real_download_resumes() {
        let m = parse(BUILTIN).unwrap();
        let e = m.models.iter().find(|e| e.id == "qwen4-dflash2").unwrap();
        let f = e.files.iter().find(|f| f.name == "config.json").unwrap();
        let root = std::env::temp_dir().join(format!("dmk-dl-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dest = root.join("config.json");
        fs::create_dir_all(&root).unwrap();
        // половина файлу вже «скачана» — решта має докачатись через Range
        let job = Job::new(f.size, "t", &root);
        fetch(&f.url, &dest, f.size, &job, 0).unwrap();
        let full = fs::read(&dest).unwrap();
        fs::remove_file(&dest).unwrap();
        fs::write(part_path(&dest), &full[..1000]).unwrap();
        fetch(&f.url, &dest, f.size, &job, 0).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), full);
        let _ = fs::remove_dir_all(&root);
    }
}
