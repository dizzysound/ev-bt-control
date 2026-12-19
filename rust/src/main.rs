fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("service") {
        let code = evbt::svc::main(args[1..].to_vec(), &evbt::svc::Env::real());
        std::process::exit(code);
    }
    use clap::Parser;
    let no_args = args.is_empty();
    let a = evbt::cli::Args::parse();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio runtime");
    std::process::exit(rt.block_on(evbt::cli::run(a, no_args)));
}
