fn main() {
    std::process::exit(
        std::process::Command::new("zig")
            .arg("dlltool")
            .args(std::env::args_os().skip(1))
            .status()
            .unwrap()
            .code()
            .unwrap_or(1),
    )
}
