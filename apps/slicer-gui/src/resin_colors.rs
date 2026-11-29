// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! The colour each resin is shown in (R121: the maintainer wanted the
//! models in the colour of the resin selected). A resin profile holds print
//! settings; the makers sell several products under one profile, each in
//! its own colours (R305: Anycubic's ABS-Like Resin 2.0, 3.0 and Pro 2 all
//! print with the "ABS-Like Resin" settings). The user says which product
//! and colour they have; picks are kept per resin in `resin_colors.json`
//! beside the window settings.

use std::collections::BTreeMap;
use std::path::PathBuf;

/// One colour a product is sold in (R297): the maker's name for it, its
/// look as a cured print, and whether it is translucent.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ResinColor {
    pub name: String,
    pub rgb: [u8; 3],
    pub clear: bool,
}

/// A product a resin profile covers, with the colours it is sold in. A
/// profile with one product may leave its name empty: the profile's own
/// name stands for it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ResinProduct {
    pub name: String,
    pub colors: Vec<ResinColor>,
}

#[derive(serde::Deserialize)]
struct Entry {
    name: String,
    hex: String,
    #[serde(default)]
    clear: bool,
}

#[derive(serde::Deserialize)]
struct RawProduct {
    name: String,
    colors: Vec<Entry>,
}

/// A resin's section: `colors` (one product, the profile's own) or
/// `products`.
#[derive(serde::Deserialize)]
struct Section {
    #[serde(default)]
    colors: Vec<Entry>,
    #[serde(default)]
    products: Vec<RawProduct>,
}

fn colors_of(entries: Vec<Entry>) -> Vec<ResinColor> {
    entries
        .into_iter()
        .filter_map(|e| Some(ResinColor { rgb: hex(&e.hex)?, name: e.name, clear: e.clear }))
        .collect()
}

/// The colour table shipped with the app (`assets/resin_colors.toml`).
fn table() -> &'static BTreeMap<String, Vec<ResinProduct>> {
    static TABLE: std::sync::OnceLock<BTreeMap<String, Vec<ResinProduct>>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let raw: BTreeMap<String, Section> =
            toml::from_str(include_str!("../assets/resin_colors.toml")).unwrap_or_default();
        raw.into_iter()
            .map(|(id, section)| {
                let mut products: Vec<ResinProduct> = section
                    .products
                    .into_iter()
                    .map(|p| ResinProduct { name: p.name, colors: colors_of(p.colors) })
                    .collect();
                if !section.colors.is_empty() {
                    products.insert(0, ResinProduct { name: String::new(), colors: colors_of(section.colors) });
                }
                (id, products)
            })
            .collect()
    })
}

fn hex(text: &str) -> Option<[u8; 3]> {
    let t = text.strip_prefix('#')?;
    if t.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(t, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

/// The products resin `id` covers, in the makers' order; a resin the table
/// does not know gets the common colours as one product.
pub(crate) fn products(id: &str) -> &'static [ResinProduct] {
    let t = table();
    t.get(id).or_else(|| t.get("default")).map_or(&[], Vec::as_slice)
}

/// What the user has of a resin: a product and its colour, by the makers'
/// names.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Pick {
    pub product: String,
    pub color: String,
}

/// A stored pick: by name (R305), or a bare colour from before.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Stored {
    Named(Pick),
    Rgb([u8; 3]),
}

fn path() -> Option<PathBuf> {
    crate::window_prefs::settings_dir().map(|d| d.join("resin_colors.json"))
}

thread_local! {
    /// Tests keep picks here instead of the user's file, so a test can pick
    /// a colour and see it take effect.
    static TEST_PICKS: std::cell::RefCell<BTreeMap<String, Pick>> = const { std::cell::RefCell::new(BTreeMap::new()) };
}

/// Screenshot runs never read or write the user's picks, so they show each
/// resin's first colour.
fn screenshot_run() -> bool {
    std::env::args_os().any(|a| a == "--screenshot")
}

fn load() -> BTreeMap<String, Pick> {
    if cfg!(test) {
        return TEST_PICKS.with(|p| p.borrow().clone());
    }
    if screenshot_run() {
        return BTreeMap::new();
    }
    let raw: BTreeMap<String, Stored> = path()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    raw.into_iter()
        .filter_map(|(id, stored)| {
            let pick = match stored {
                Stored::Named(pick) => pick,
                // A bare colour from before: the product colour it matches.
                Stored::Rgb(rgb) => products(&id).iter().find_map(|p| {
                    p.colors
                        .iter()
                        .find(|c| c.rgb == rgb)
                        .map(|c| Pick { product: p.name.clone(), color: c.name.clone() })
                })?,
            };
            Some((id, pick))
        })
        .collect()
}

fn save(all: &BTreeMap<String, Pick>) {
    if cfg!(test) {
        TEST_PICKS.with(|p| *p.borrow_mut() = all.clone());
        return;
    }
    if screenshot_run() {
        return;
    }
    if let (Some(p), Ok(bytes)) = (path(), serde_json::to_vec_pretty(all)) {
        let _ = std::fs::write(p, bytes);
    }
}

/// Remembers the product and colour of resin `id` the user has, or forgets
/// it (`None`: back to the first one).
pub(crate) fn set(id: &str, pick: Option<Pick>) {
    let mut all = load();
    match pick {
        Some(pick) => all.insert(id.to_string(), pick),
        None => all.remove(id),
    };
    save(&all);
}

/// The product and colour resin `id` is shown in: the user's pick while it
/// is still in the table, else the first product's first colour.
pub(crate) fn chosen(id: &str) -> Option<(&'static ResinProduct, &'static ResinColor)> {
    let list = products(id);
    let picked = load().get(id).and_then(|pick| {
        let product = list.iter().find(|p| p.name == pick.product)?;
        Some((product, product.colors.iter().find(|c| c.name == pick.color)?))
    });
    picked.or_else(|| list.iter().find_map(|p| Some((p, p.colors.first()?))))
}

/// The product and colour names of resin `id` the user has (R341: settings
/// can differ by both); `None`s when the resin has no colour list.
pub(crate) fn chosen_names(id: &str) -> (Option<String>, Option<String>) {
    chosen(id).map_or((None, None), |(p, c)| (Some(p.name.clone()), Some(c.name.clone())))
}

/// The product of resin `id` the user has, named when the profile covers
/// several ("ABS-Like Resin 2.0"); empty otherwise (R310: shown over the
/// swatch's colours).
pub(crate) fn chosen_product_label(id: &str) -> String {
    match chosen(id) {
        Some((product, _)) if products(id).len() > 1 => product.name.clone(),
        _ => String::new(),
    }
}

/// The colour models and supports are drawn in: the product colour the
/// user has (R305), else the colour in the resin's name.
pub(crate) fn body_color(id: &str, name: &str) -> slint::Color {
    match chosen(id) {
        Some((_, c)) => slint::Color::from_rgb_u8(c.rgb[0], c.rgb[1], c.rgb[2]),
        None => crate::slice_panel::resin_color(name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R297, R305: every bundled resin has its makers' products and
    /// colours, each colour distinct within its product; without a pick a
    /// resin is drawn in its first product's first colour.
    #[test]
    fn models_take_the_resin_colour() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/profiles/materials");
        for entry in std::fs::read_dir(root).unwrap() {
            let id = entry.unwrap().path().file_stem().unwrap().to_string_lossy().into_owned();
            assert!(table().contains_key(&id), "{id} has no colours in resin_colors.toml");
            for product in products(&id) {
                assert!(!product.colors.is_empty(), "{id} {}: no colours", product.name);
                let mut seen: Vec<[u8; 3]> = product.colors.iter().map(|c| c.rgb).collect();
                seen.sort();
                seen.dedup();
                assert_eq!(seen.len(), product.colors.len(), "{id} {}: two colours look the same", product.name);
            }
            // R307: every resin names the products sold under it.
            assert!(products(&id).iter().all(|p| !p.name.is_empty()), "{id}: a product without a name");
        }
        let green = body_color("phrozen-nylon-green", "Phrozen Nylon Green");
        assert!(green.green() > green.red() && green.green() > green.blue());
        let first = products("elegoo-standard")[0].colors[0].rgb;
        let shown = body_color("elegoo-standard", "Elegoo Standard Resin");
        assert_eq!([shown.red(), shown.green(), shown.blue()], first);
        assert!(products("sirayatech-craft-ultra-clear-saturn4")[0].colors[0].clear);
        assert!(!products("an-unknown-resin").is_empty(), "unknown resins get the common colours");
        let shader = include_str!("mesh_render/shaders/mesh_render.wgsl");
        assert!(shader.contains("var own = scene.resin.rgb;"));
    }

    /// R305: Anycubic's ABS-like profile knows the products sold under it
    /// and their colours as Anycubic's store lists them, hex codes included.
    #[test]
    fn a_resin_knows_its_products_and_their_colours() {
        let names: Vec<&str> = products("anycubic-abs-like").iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["ABS-Like Resin 2.0", "ABS-Like Resin 3.0", "ABS-Like Resin Pro 2"]);
        let v2 = &products("anycubic-abs-like")[0];
        let gray = v2.colors.iter().find(|c| c.name == "Gray").unwrap();
        assert_eq!(gray.rgb, [0x7e, 0x93, 0xa7]);
        assert!(v2.colors.iter().find(|c| c.name == "Translucent Yellow").unwrap().clear);
        // Pro 2 sells a Blue and a Purple that 2.0 does not.
        assert!(products("anycubic-abs-like")[2].colors.iter().any(|c| c.name == "Purple"));
        assert!(!v2.colors.iter().any(|c| c.name == "Purple"));
        // R307: resins added with their makers' products and settings.
        let tough: Vec<&str> = products("anycubic-tough").iter().map(|p| p.name.as_str()).collect();
        assert_eq!(tough, ["Tough Resin Ultra", "Tough Resin 2.0"]);
        assert_eq!(products("resione-ww123")[0].colors.len(), 6);
        // R319: colours measured from the makers' own photos of each colour:
        // Elegoo's "Maroon" prints coral, not the dark wine red its name
        // suggested; its "Blue" a light cyan blue.
        let elegoo = &products("elegoo-standard")[0].colors;
        let colour = |n: &str| elegoo.iter().find(|c| c.name == n).unwrap().rgb;
        assert_eq!(colour("Maroon"), [0xc8, 0x6e, 0x6f]);
        assert!(colour("Blue")[1] > 0xb0, "light cyan blue: {:?}", colour("Blue"));
    }

    /// R305: the product and colour picked are what models are drawn in,
    /// and what the sidebar names; a pick no longer in the table falls back
    /// to the first colour.
    #[test]
    fn a_pick_takes_effect() {
        let id = "anycubic-abs-like";
        set(id, Some(Pick { product: "ABS-Like Resin Pro 2".into(), color: "Purple".into() }));
        let shown = body_color(id, "Anycubic ABS-Like Resin");
        assert_eq!([shown.red(), shown.green(), shown.blue()], [0x8a, 0x7c, 0xb8]);
        assert_eq!(chosen_product_label(id), "ABS-Like Resin Pro 2");
        set(id, Some(Pick { product: "ABS-Like Resin 9".into(), color: "Gold".into() }));
        assert_eq!(chosen(id).unwrap().1.name, "Gray");
        set(id, None);
        assert_eq!(chosen_product_label(id), "ABS-Like Resin 2.0");
        assert_eq!(chosen(id).unwrap().1.name, "Gray");
        // A one-product resin is not named over its colours.
        assert_eq!(chosen_product_label("anycubic-craftsman"), "");
    }
}
