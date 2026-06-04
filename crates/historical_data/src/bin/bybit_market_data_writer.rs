#[tokio::main]
async fn main() -> anyhow::Result<()> {
    algo_mm_historical_data::bybit::run_from_env().await
}
