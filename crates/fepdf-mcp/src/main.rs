//! fepdf MCP Server Binary.
//!
//! This is the entry point for the stdio-based MCP server.

use fepdf_mcp::run_server;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    run_server(&args).await
}
