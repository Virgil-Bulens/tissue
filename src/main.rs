use clap::Parser;

#[tokio::main]
async fn main() {
    let args = tissue::cli::Args::parse();
    let status = match tissue::cli::run(args).await {
        Ok(status) => status,
        Err(error) => {
            eprintln!("tissue: {error:#}");
            2
        }
    };
    std::process::exit(status);
}
