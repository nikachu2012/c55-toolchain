fn main() {
    std::process::exit(c55::cli::objcopy_main(std::env::args().skip(1).collect()));
}
