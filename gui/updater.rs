//! The updater's state as JSON for the page and the deck (`GET /api/state`'s
//! `update` part and `GET /api/update`). The updater itself is
//! `bananasplit::update` (core); only the JSON lives here, with `jstr`.

use super::jstr;
use crate::update::{Method, Phase, RELEASES_PAGE, Updater, VERSION, newer};
use std::fmt::Write as _;

/// For the page's state (every frame): small. `auto`: automatic updates are on.
pub fn json(u: &Updater, o: &mut String, auto: bool) {
    let st = u.status();
    let _ = write!(o, "{{\"auto\":{auto},\"phase\":\"{}\",\"current\":", st.phase.as_str());
    jstr(o, VERSION);
    o.push_str(",\"latest\":");
    match &st.offer {
        Some(of) => jstr(o, &of.version),
        None => o.push_str("null"),
    }
    o.push_str(",\"installed\":");
    match &st.installed {
        Some(v) => jstr(o, v),
        None => o.push_str("null"),
    }
    o.push_str(",\"message\":");
    jstr(o, &st.message);
    let ago = st.checked.map(|c| c.elapsed().as_secs());
    let can = matches!(st.phase, Phase::Available | Phase::Prepared | Phase::Failed)
        && !matches!(st.method, Method::Manual(_))
        && st.offer.as_ref().is_some_and(|of| newer(&of.version, st.installed.as_deref().unwrap_or(VERSION)));
    let _ = write!(
        o,
        ",\"got\":{},\"total\":{},\"method\":\"{}\",\"canInstall\":{can},\"checkedAgo\":{},\"rev\":{}}}",
        st.got,
        st.total,
        st.method.as_str(),
        ago.map_or("null".into(), |a| a.to_string()),
        st.rev
    );
}

/// `GET /api/update`: the release's page and notes too.
pub fn details_json(u: &Updater) -> String {
    let st = u.status();
    let mut o = String::from("{\"page\":");
    jstr(&mut o, st.offer.as_ref().map_or(RELEASES_PAGE, |of| of.page.as_str()));
    o.push_str(",\"notes\":");
    jstr(&mut o, st.offer.as_ref().map_or("", |of| of.notes.as_str()));
    o.push_str(",\"manual\":");
    match &st.method {
        Method::Manual(why) if !why.is_empty() => jstr(&mut o, why),
        _ => o.push_str("null"),
    }
    let _ = write!(o, ",\"rev\":{}}}", st.rev);
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::Json;

    #[test]
    fn an_idle_updater_says_so_in_json() {
        let u = Updater::start();
        let mut o = String::new();
        json(&u, &mut o, false);
        assert!(
            o.starts_with(&format!("{{\"auto\":false,\"phase\":\"idle\",\"current\":\"{VERSION}\",\"latest\":null,")),
            "{o}"
        );
        Json::parse(&o).unwrap();
        Json::parse(&details_json(&u)).unwrap();
        u.shutdown();
    }
}
