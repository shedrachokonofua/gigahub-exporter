fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 2 && args[1] == "--version" {
        println!(
            "gigahub-exporter {} ({})",
            env!("GIGAHUB_EXPORTER_BUILD_VERSION"),
            env!("GIGAHUB_EXPORTER_GIT_REV")
        );
        return;
    }
    println!("gigahub-exporter");
}
