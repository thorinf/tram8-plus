fn main() {
    if std::env::args().any(|arg| arg == "--smoke") {
        tram8_bridge::editor::smoke();
    } else {
        tram8_bridge::editor::preview();
    }
}
