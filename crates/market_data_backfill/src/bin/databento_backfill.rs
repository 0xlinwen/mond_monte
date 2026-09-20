#[tokio::main]
async fn main() -> anyhow::Result<()> {
    algo_mm_market_data::databento::run_backfill_from_env().await
}
