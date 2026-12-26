//! Puts the browser's half (`../web`, made by `cargo run -p dash-site`)
//! inside the program.

fn main() {
    dash_site::embed("../web/dist");
}
