//! `bananasplit-ui [PORT]`: the native window against a running BananaSplit
//! (default port 8790). The token comes from `BANANASPLIT_PAGE_TOKEN`, as a
//! window process gets it; without it the protected operations are refused.

fn main() {
    let port = std::env::args().nth(1).and_then(|p| p.parse().ok()).unwrap_or(8790);
    let token = std::env::var("BANANASPLIT_PAGE_TOKEN").unwrap_or_default();
    let conn = bananasplit_ui::net::Conn { port, token };
    if let Err(e) = bananasplit_ui::run(conn, "BananaSplit") {
        eprintln!("bananasplit-ui: {e}");
        std::process::exit(1);
    }
}
