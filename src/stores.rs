//! The games of the Epic Games launcher and of the Battle.net app for the cover flow, as
//! [`crate::steam`] does for Steam. Only the files the two apps keep on this computer are read:
//! nothing is downloaded, no account is touched and no file with a login is opened.
//!
//! Epic (`%LOCALAPPDATA%\com.epicgames.eglv2`):
//! * `installations.jsonl` - the installed games, one line per change;
//! * `cache/prod/catalog-cache.json` - names and pictures (each with its md5);
//! * `images/<md5>.jpg` - the covers the launcher has already shown;
//! * `cache/prod/account/<id>/library-cache.json` - the games that are owned;
//! * `last-played.json` - when they were last started;
//! * `%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests\*.item` - the installed games of the
//!   older launcher, which keeps no covers (they get a drawn card with the name).
//!
//! Battle.net:
//! * `%ProgramData%\Battle.net\Agent\product.db` - the installed games;
//! * `%LOCALAPPDATA%\Battle.net\Cache` - names and covers, in files named after their hash;
//! * `%APPDATA%\Battle.net\Battle.net.config` - when they were last played.

use crate::lhm::{parse_json, Json};
use crate::steam::{self, Cover, CoverKind, Library, SteamGame};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Whose games the cover flow shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Shop {
    #[default]
    Steam,
    Epic,
    BattleNet,
}

impl Shop {
    /// The store of a screen of the `layout` list.
    pub fn from_layout(name: &str) -> Option<Shop> {
        Some(match name {
            "steam" => Shop::Steam,
            "epic" => Shop::Epic,
            "battlenet" => Shop::BattleNet,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Shop::Steam => "Steam",
            Shop::Epic => "Epic Games",
            Shop::BattleNet => "Battle.net",
        }
    }

    /// The setting with the folder.
    pub fn path_key(self) -> &'static str {
        match self {
            Shop::Steam => "steam_path",
            Shop::Epic => "epic_path",
            Shop::BattleNet => "battlenet_path",
        }
    }
}

/// Where to look and what to show.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Options {
    /// The data folder of the Epic launcher (`None` = the usual one).
    pub epic_path: Option<PathBuf>,
    /// Every game that is owned, not only the installed ones.
    pub epic_owned: bool,
    /// The folder with Battle.net's `product.db` (`None` = the usual one).
    pub battlenet_path: Option<PathBuf>,
}

fn entries(j: Option<&Json>) -> &[(String, Json)] {
    match j {
        Some(Json::Obj(v)) => v,
        _ => &[],
    }
}

fn items(j: Option<&Json>) -> &[Json] {
    match j {
        Some(Json::Arr(v)) => v,
        _ => &[],
    }
}

fn is_true(j: &Json, key: &str) -> bool {
    matches!(j.get(key), Some(Json::Bool(true)))
}

fn read_json(p: &Path) -> Option<Json> {
    parse_json(std::fs::read_to_string(p).ok()?.trim_start_matches('\u{feff}').trim())
}

/// The number the cover flow knows a game by.
fn number(id: &str) -> u32 {
    id.bytes().fold(0x811c_9dc5, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193))
}

fn library(root: &Path, mut games: Vec<SteamGame>) -> Library {
    games.sort_by_cached_key(|g| (std::cmp::Reverse(g.last_played), g.dir.as_os_str().is_empty(), g.name.to_lowercase()));
    Library { root: root.to_path_buf(), games }
}

fn is_hash(s: &str) -> bool {
    s.len() >= 8 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

// ------------------------------------------------------------------------- Epic

/// The picture of a game of the catalog that the launcher has on disk: the tall one, else a banner.
fn epic_cover(data: &Path, item: &Json) -> Option<Cover> {
    let wanted = [
        ("DieselGameBoxTall", CoverKind::Portrait),
        ("OfferImageTall", CoverKind::Portrait),
        ("DieselGameBox", CoverKind::Wide),
        ("OfferImageWide", CoverKind::Wide),
    ];
    wanted.iter().find_map(|(kind, shape)| {
        let pictures = items(item.get("keyImages")).iter().filter(|k| k.str("type") == Some(kind));
        pictures.filter_map(|k| k.str("md5")).filter(|m| is_hash(m)).find_map(|m| {
            let file = |ext: &&str| data.join("images").join(format!("{m}.{ext}"));
            ["jpg", "png", "webp", "jpeg"].iter().map(file).find(|p| p.is_file()).map(|path| Cover { path, kind: *shape })
        })
    })
}

/// Whether the catalog says this is a game and not an extra of one, a soundtrack or an engine.
fn is_epic_title(item: &Json) -> bool {
    !matches!(item.get("mainGameItem"), Some(Json::Obj(_))) && items(item.get("categories")).iter().any(|c| c.str("path") == Some("games"))
}

/// The installed games of the launcher: item -> folder.
fn epic_installed(data: &Path) -> HashMap<String, PathBuf> {
    let mut last: HashMap<String, Json> = HashMap::new();
    let text = std::fs::read_to_string(data.join("installations.jsonl")).unwrap_or_default();
    for line in text.lines().filter_map(|l| parse_json(l.trim())) {
        if let Some(id) = line.str("installationId").map(str::to_string) {
            last.insert(id, line);
        }
    }
    let game = |l: &Json| Some((l.str("itemId")?.to_string(), PathBuf::from(l.str("dir")?)));
    last.values().filter(|l| is_true(l, "complete")).filter_map(game).filter(|(_, d)| d.is_dir()).collect()
}

/// Unix time each item was last started.
fn epic_played(data: &Path) -> HashMap<String, u64> {
    let mut out: HashMap<String, u64> = HashMap::new();
    let file = read_json(&data.join("last-played.json"));
    for (id, when) in entries(file.as_ref()).iter().flat_map(|(_, games)| entries(Some(games))) {
        let (Some(item), Json::Str(when)) = (id.split(':').nth(1), when) else { continue };
        if let Ok(t) = chrono::DateTime::parse_from_rfc3339(when) {
            let e = out.entry(item.to_string()).or_default();
            *e = (*e).max(t.timestamp().max(0) as u64);
        }
    }
    out
}

/// The file of the account used last: the items that are owned, with their names.
fn epic_owned(data: &Path) -> Vec<(String, String)> {
    let accounts = std::fs::read_dir(data.join("cache/prod/account")).into_iter().flatten().flatten();
    let files = accounts.map(|a| a.path().join("library-cache.json"));
    let newest = files.filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f))).max();
    let lib = newest.and_then(|(_, f)| read_json(&f));
    let game = |i: &Json| Some((i.get("appId")?.str("itemId")?.to_string(), i.str("title").unwrap_or_default().to_string()));
    items(lib.as_ref().and_then(|l| l.get("items"))).iter().filter(|i| is_true(i, "owned")).filter_map(game).collect()
}

/// The games of the Epic launcher: `data` = its folder, `manifests` = the one of the older launcher.
/// `None` when neither is there.
pub fn load_epic(data: &Path, manifests: &Path, owned: bool) -> Option<Library> {
    if !data.is_dir() && !manifests.is_dir() {
        return None;
    }
    let catalog = read_json(&data.join("cache/prod/catalog-cache.json"));
    let catalog: HashMap<&str, &Json> =
        entries(catalog.as_ref().and_then(|c| c.get("items"))).iter().filter_map(|(id, x)| Some((id.as_str(), x.get("item")?))).collect();
    let played = epic_played(data);
    let mut found: Vec<(String, String, PathBuf)> = epic_installed(data)
        .into_iter()
        .filter(|(id, _)| catalog.get(id.as_str()).is_none_or(|i| is_epic_title(i)))
        .map(|(id, dir)| (id, dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), dir))
        .collect();
    for e in std::fs::read_dir(manifests).into_iter().flatten().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "item")) {
        let Some(m) = read_json(&e.path()) else { continue };
        let (Some(id), Some(dir)) = (m.str("CatalogItemId"), m.str("InstallLocation").map(PathBuf::from)) else { continue };
        let extra = m.str("MainGameCatalogItemId").is_some_and(|main| !main.is_empty() && main != id);
        let kinds = items(m.get("AppCategories"));
        let tool = !kinds.is_empty() && !kinds.contains(&Json::Str("games".into()));
        if !extra && !tool && !is_true(&m, "bIsIncompleteInstall") && dir.is_dir() && !found.iter().any(|f| f.0 == id) {
            found.push((id.to_string(), m.str("DisplayName").unwrap_or_default().to_string(), dir));
        }
    }
    if owned {
        for (id, title) in epic_owned(data) {
            // (what the catalog does not know may be anything)
            if catalog.get(id.as_str()).is_some_and(|i| is_epic_title(i)) && !found.iter().any(|f| f.0 == id) {
                found.push((id, title, PathBuf::new()));
            }
        }
    }
    let game = |(id, name, dir): (String, String, PathBuf)| {
        let item = catalog.get(id.as_str());
        let title = item.and_then(|i| i.str("title")).map(str::trim).filter(|t| !t.is_empty());
        SteamGame {
            appid: number(&id),
            name: title.unwrap_or(name.trim()).to_string(),
            dir,
            last_played: played.get(&id).copied().unwrap_or(0),
            playtime_min: None,
            cover: item.and_then(|i| epic_cover(data, i)),
        }
    };
    Some(library(data, found.into_iter().map(game).filter(|g| !g.name.is_empty()).collect()))
}

// ------------------------------------------------------------------- Battle.net

/// The fields of a protobuf message that hold bytes: (number, bytes). What cannot be read ends it.
fn fields(b: &[u8]) -> Vec<(u64, &[u8])> {
    fn varint(b: &[u8], i: &mut usize) -> Option<u64> {
        let mut r = 0u64;
        for shift in (0..64).step_by(7) {
            let c = *b.get(*i)?;
            *i += 1;
            r |= ((c & 127) as u64) << shift;
            if c < 128 {
                return Some(r);
            }
        }
        None
    }
    fn next<'a>(b: &'a [u8], i: &mut usize) -> Option<(u64, Option<&'a [u8]>)> {
        let tag = varint(b, i)?;
        let len = match tag & 7 {
            0 => {
                varint(b, i)?;
                return Some((tag >> 3, None));
            }
            1 => 8,
            5 => 4,
            2 => usize::try_from(varint(b, i)?).ok()?,
            _ => return None,
        };
        let s = b.get(*i..i.checked_add(len)?)?;
        *i += len;
        Some((tag >> 3, (tag & 7 == 2).then_some(s)))
    }
    let (mut out, mut i) = (Vec::new(), 0);
    while let Some((n, s)) = next(b, &mut i) {
        out.extend(s.map(|s| (n, s)));
    }
    out
}

/// The installed games in `product.db`: the name Battle.net uses for them and the folder.
fn battlenet_installed(db: &[u8]) -> Vec<(String, PathBuf)> {
    let get = |f: &[(u64, &[u8])], n: u64| f.iter().find(|x| x.0 == n).map(|x| x.1.to_vec()).unwrap_or_default();
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    for (_, product) in fields(db).into_iter().filter(|f| f.0 == 1) {
        let p = fields(product);
        let (uid, settings) = (String::from_utf8_lossy(&get(&p, 1)).to_string(), get(&p, 3));
        let dir = PathBuf::from(String::from_utf8_lossy(&get(&fields(&settings), 1)).to_string());
        if !matches!(uid.as_str(), "" | "agent" | "battle.net" | "bna") && dir.is_dir() && !out.iter().any(|o| o.0 == uid) {
            out.push((uid, dir));
        }
    }
    out
}

/// Name and cover of the games `uids` from the cache of the app.
fn battlenet_art(cache: &Path, uids: &[String]) -> HashMap<String, (Option<String>, Option<Cover>)> {
    let mut best: HashMap<String, (f64, Json)> = HashMap::new();
    let dirs = |p: &Path| std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    for f in dirs(cache).iter().flat_map(|a| dirs(a)).flat_map(|b| dirs(&b)) {
        // the descriptions are small; the pictures among them are not text
        if f.metadata().map_or(true, |m| !m.is_file() || m.len() > 1 << 20) {
            continue;
        }
        let Some(text) = std::fs::read(&f).ok().filter(|b| b.first() == Some(&b'{')).and_then(|b| String::from_utf8(b).ok()) else { continue };
        if !text.contains("\"installs\"") || !uids.iter().any(|u| text.contains(&format!("\"{u}\""))) {
            continue;
        }
        let Some(j) = parse_json(text.trim()) else { continue };
        let version = if let Some(Json::Num(v)) = j.get("version") { *v } else { 0.0 };
        for u in uids.iter().filter(|u| j.get("installs").is_some_and(|i| i.get(u).is_some())) {
            if best.get(u).is_none_or(|b| version > b.0) {
                best.insert(u.clone(), (version, j.clone()));
            }
        }
    }
    let art = |(uid, (_, j)): (String, (f64, Json))| {
        let products = items(j.get("products"));
        // a family (World of Warcraft) has several: the one that names this version, else the first
        let named = |p: &&Json| entries(p.get("base").and_then(|b| b.get("types"))).iter().any(|(_, t)| t.str("uid") == Some(&uid));
        let base = products.iter().find(named).or(products.first()).and_then(|p| p.get("base"));
        let text = |key: &str| j.get("strings")?.get("default")?.str(base?.str(key)?);
        let name = text("name").map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
        let hash = || j.get("files")?.get("default")?.get(base?.str("key_art")?)?.str("hash").filter(|h| is_hash(h));
        let path = hash().map(|h| cache.join(&h[..2]).join(&h[2..4]).join(h)).filter(|p| p.is_file());
        let cover = path.map(|path| Cover { path, kind: CoverKind::Portrait });
        (uid, (name, cover))
    };
    best.into_iter().map(art).collect()
}

/// The installed games of Battle.net: `agent` = the folder with `product.db`, `cache` = the one with
/// the pictures, `config` = the settings of the app. `None` without the first.
pub fn load_battlenet(agent: &Path, cache: &Path, config: &Path) -> Option<Library> {
    let installed = battlenet_installed(&std::fs::read(agent.join("product.db")).ok()?);
    let uids: Vec<String> = installed.iter().map(|g| g.0.clone()).collect();
    let mut art = battlenet_art(cache, &uids);
    let config = read_json(config);
    let played = |uid: &str| config.as_ref()?.get("Games")?.get(uid)?.str("LastPlayed")?.trim().parse().ok();
    let game = |(uid, dir): (String, PathBuf)| {
        let (name, cover) = art.remove(&uid).unwrap_or_default();
        let folder = || dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| uid.clone());
        SteamGame { appid: number(&uid), name: name.unwrap_or_else(folder), last_played: played(&uid).unwrap_or(0), playtime_min: None, cover, dir }
    };
    Some(library(agent, installed.into_iter().map(game).collect()))
}

// -------------------------------------------------------------- shared, in background

fn load(shop: Shop, o: &Options) -> Option<Library> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from).unwrap_or_default();
    match shop {
        Shop::Steam => None,
        Shop::Epic => {
            let data = o.epic_path.clone().unwrap_or_else(|| var("LOCALAPPDATA").join("com.epicgames.eglv2"));
            load_epic(&data, &var("ProgramData").join("Epic/EpicGamesLauncher/Data/Manifests"), o.epic_owned)
        }
        Shop::BattleNet => {
            let agent = o.battlenet_path.clone().unwrap_or_else(|| var("ProgramData").join("Battle.net/Agent"));
            load_battlenet(&agent, &var("LOCALAPPDATA").join("Battle.net/Cache"), &var("APPDATA").join("Battle.net/Battle.net.config"))
        }
    }
}

struct Shelf {
    lib: Option<Arc<Library>>,
    /// When and with which options it was read.
    read: Option<(Instant, Options)>,
    loading: bool,
}

const EMPTY: Shelf = Shelf { lib: None, read: None, loading: false };
static SHELVES: [Mutex<Shelf>; 2] = [Mutex::new(EMPTY), Mutex::new(EMPTY)];

fn shelf(shop: Shop) -> &'static Mutex<Shelf> {
    &SHELVES[(shop == Shop::BattleNet) as usize]
}

/// How often the games are read again.
const REFRESH: Duration = Duration::from_secs(300);

/// Starts reading the games in the background when they were never read, are old or are wanted
/// otherwise. Cheap to call every frame.
pub fn request(shop: Shop, steam_path: Option<&Path>, o: &Options) {
    if shop == Shop::Steam {
        return steam::request(steam_path);
    }
    {
        let Ok(mut s) = shelf(shop).lock() else { return };
        if s.loading || s.read.as_ref().is_some_and(|(t, with)| t.elapsed() < REFRESH && with == o) {
            return;
        }
        s.loading = true;
    }
    let o = o.clone();
    std::thread::spawn(move || {
        let lib = load(shop, &o).map(Arc::new);
        if let Ok(mut s) = shelf(shop).lock() {
            *s = Shelf { lib, read: Some((Instant::now(), o)), loading: false };
        }
    });
}

/// The games read so far.
pub fn shared(shop: Shop) -> Option<Arc<Library>> {
    match shop {
        Shop::Steam => steam::shared(),
        _ => shelf(shop).lock().ok().and_then(|s| s.lib.clone()),
    }
}

/// Reads at once (previews).
pub fn load_now(shop: Shop, steam_path: Option<&Path>, o: &Options) -> Option<Arc<Library>> {
    match shop {
        Shop::Steam => steam::load_now(steam_path),
        _ => load(shop, o).map(Arc::new),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let d = std::env::temp_dir().join(format!("trofeo-stores-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&d).unwrap();
            Folder(d)
        }
        fn put(&self, path: &str, what: impl AsRef<[u8]>) -> PathBuf {
            let p = self.0.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, what).unwrap();
            p
        }
        /// A folder of a game, as it is written in a JSON text.
        fn game(&self, name: &str) -> String {
            let d = self.0.join(name);
            std::fs::create_dir_all(&d).unwrap();
            d.to_string_lossy().replace('\\', "\\\\")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn names(l: &Library) -> Vec<&str> {
        l.games.iter().map(|g| g.name.as_str()).collect()
    }

    #[test]
    fn epic_shows_the_installed_games_and_the_owned_ones_when_asked() {
        let f = Folder::new("epic");
        let none = f.0.join("nothing");
        assert!(load_epic(&none, &none, true).is_none());
        let item = |title: &str, kind: &str, main: &str, pic: &str| {
            format!(r#"{{"item":{{"title":"{title}","categories":[{{"path":"{kind}"}}],"mainGameItem":{main},"keyImages":[{{"type":"DieselGameBox","md5":"99999999"}},{{"type":"DieselGameBoxTall","md5":"{pic}"}}]}}}}"#)
        };
        f.put("cache/prod/catalog-cache.json", format!(
            r#"{{"items":{{"i1":{},"i2":{},"i3":{},"i4":{},"i5":{}}},"locale":"it"}}"#,
            item("Tiny Orchard", "games", "null", "aaaaaaaa"), item("Moon Miners", "games", "null", "bbbbbbbb"),
            item("Moon Miners: Hats", "games", r#"{"id":"i2"}"#, "cccccccc"), item("Some Engine", "engines", "null", "dddddddd"),
            item("Gone Away", "games", "null", "../../secret")));
        let tall = f.put("images/aaaaaaaa.jpg", "x");
        let wide = f.put("images/99999999.jpg", "x");
        let (orchard, away) = (f.game("Epic Games/TinyOrchard"), f.0.join("removed").to_string_lossy().replace('\\', "/"));
        f.put("installations.jsonl", format!(
            "{{\"version\":1,\"entries\":0}}\n{{\"installationId\":\"A\",\"complete\":false,\"dir\":\"{orchard}\",\"itemId\":\"i1\"}}\n{{\"installationId\":\"A\",\"complete\":true,\"dir\":\"{orchard}\",\"itemId\":\"i1\"}}\n{{\"installationId\":\"B\",\"complete\":true,\"dir\":\"{away}\",\"itemId\":\"i5\"}}\nbroken\n"));
        let owned = |id: &str, yes: bool| format!(r#"{{"appId":{{"itemId":"{id}"}},"title":"T","owned":{yes}}}"#);
        f.put("cache/prod/account/me/library-cache.json", format!(r#"{{"items":[{},{},{},{},{},{}]}}"#, owned("i1", true), owned("i2", true), owned("i3", true), owned("i4", true), owned("i5", false), owned("unknown", true)));
        f.put("last-played.json", r#"{"me":{"ns:i1:App":"2026-12-26T11:10:15.349520+00:00","odd":"x"}}"#);
        let l = load_epic(&f.0, &none, false).unwrap();
        assert_eq!(names(&l), ["Tiny Orchard"]);
        assert_eq!(l.games[0].last_played, 1_798_283_415);
        assert_eq!(l.games[0].cover, Some(Cover { path: tall, kind: CoverKind::Portrait }));
        assert!(l.game_for_exe(&f.0.join("Epic Games/TinyOrchard/bin/game.exe")).is_some());
        // no extras, engines or games that were given back; a banner when there is no tall picture
        let l = load_epic(&f.0, &none, true).unwrap();
        assert_eq!(names(&l), ["Tiny Orchard", "Moon Miners"]);
        assert_eq!(l.games[1].cover, Some(Cover { path: wide, kind: CoverKind::Wide }));
        assert!(l.game_for_exe(&f.0.join("other/game.exe")).is_none());
        // the older launcher: names and folders only
        let old = f.game("Old/Harbor");
        let manifest = |id: &str, main: &str, kind: &str| format!(r#"{{"DisplayName":"Harbor {id}","CatalogItemId":"{id}","MainGameCatalogItemId":"{main}","InstallLocation":"{old}","bIsIncompleteInstall":false,"AppCategories":["{kind}"]}}"#);
        f.put("Manifests/1.item", manifest("h1", "h1", "games"));
        f.put("Manifests/2.item", manifest("h2", "h1", "games"));
        f.put("Manifests/3.item", manifest("h3", "", "plugins"));
        let l = load_epic(&none, &f.0.join("Manifests"), false).unwrap();
        assert_eq!((names(&l), l.games[0].cover.clone()), (vec!["Harbor h1"], None));
    }

    fn field(n: u8, b: &[u8]) -> Vec<u8> {
        let mut out = vec![n << 3 | 2];
        let mut len = b.len();
        while len > 127 {
            out.push(len as u8 | 128);
            len >>= 7;
        }
        out.push(len as u8);
        out.extend(b);
        out
    }

    #[test]
    fn battlenet_shows_the_installed_games_with_their_covers() {
        let f = Folder::new("bnet");
        assert!(load_battlenet(&f.0, &f.0, &f.0).is_none());
        let product = |uid: &str, dir: &Path| {
            let settings = [field(1, dir.to_string_lossy().as_bytes()), vec![3 << 3, 2]].concat();
            field(1, &[field(1, uid.as_bytes()), field(2, b"x"), field(3, &settings)].concat())
        };
        let (cards, war) = (f.0.join("Cards"), f.0.join("War of Hats"));
        f.game("Cards");
        f.game("War of Hats");
        let db = [product("agent", &f.0), product("battle.net", &f.0), product("cards_beta", &cards), product("war", &war), product("gone", &f.0.join("gone")), vec![6 << 3, 0x90, 1]].concat();
        f.put("product.db", &db);
        let hash = "0123456789abcdef";
        let pic = f.put(&format!("cache/01/23/{hash}"), [0x89, b'P', b'N', b'G']);
        let text = |version: u32, name: &str| format!(
            r##"{{"files":{{"default":{{"c#ART":{{"hash":"{hash}"}}}}}},"installs":{{"cards_beta":{{}}}},"products":[{{"base":{{"key_art":"c#OTHER","name":"c#NO"}}}},{{"base":{{"key_art":"c#ART","name":"c#NAME","types":{{"retail":{{"uid":"cards_beta"}}}}}}}}],"strings":{{"default":{{"c#NAME":"{name}"}}}},"version":{version}}}"##);
        f.put("cache/aa/aa/aaaa", text(3, "New Cards"));
        f.put("cache/bb/bb/bbbb", text(2, "Old Cards"));
        f.put("cache/cc/cc/cccc", "{ \"installs\" \"cards_beta\" broken");
        let config = f.put("app.config", r#"{"Games":{"war":{"LastPlayed":"0"},"cards_beta":{"LastPlayed":"1798283291"}}}"#);
        let l = load_battlenet(&f.0, &f.0.join("cache"), &config).unwrap();
        assert_eq!(names(&l), ["New Cards", "War of Hats"]);
        assert_eq!((l.games[0].last_played, l.games[0].cover.clone()), (1_798_283_291, Some(Cover { path: pic, kind: CoverKind::Portrait })));
        assert_eq!((l.games[1].last_played, l.games[1].cover.clone()), (0, None));
        // a file cut anywhere gives what can be read
        for cut in 0..db.len() {
            battlenet_installed(&db[..cut]);
        }
        assert!(battlenet_installed(&[0xff; 40]).is_empty());
    }
}
