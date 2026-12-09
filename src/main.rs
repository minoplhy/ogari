// SPDX-License-Identifier: MIT
//! Thin binary entry point: everything lives in the library.

#[actix_web::main]
async fn main() {
    std::process::exit(ogari::cli::run(std::env::args().skip(1).collect()).await);
}
