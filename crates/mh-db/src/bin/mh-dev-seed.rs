//! Crea una base de demostración con datos ficticios y escribe en stdout
//! (JSON) la URL del rol de aplicación, las empresas y los tokens.
//! Solo para desarrollo local y pruebas e2e. Requiere MH_TEST_ADMIN_URL.
//!
//!   cargo run -p mh-db --features test-harness --bin mh-dev-seed > seed.json
//!   cargo run -p mh-db --features test-harness --bin mh-dev-seed -- --drop <db>

use mh_db::testing::TestDb;
use sqlx::ConnectOptions;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--drop") {
        let name = args.get(2).ok_or("falta el nombre de la base")?;
        if !name.starts_with("mh_test_")
            || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err("solo se borran bases mh_test_*".into());
        }
        mh_db::testing::drop_database(name).await?;
        return Ok(());
    }
    let db = TestDb::new().await?;
    let s = &db.seed;
    let out = serde_json::json!({
        "database": db.name,
        "app_url": db.app_url(),
        "worker_url": db.worker.connect_options().to_url_lossy().to_string(),
        "companies": { "mh": s.mh, "mjgv": s.mjgv, "cfn": s.cfn },
        "tokens": {
            "ana": s.ana_token, "beto": s.beto_token, "carla": s.carla_token,
            "dana": s.dana_token, "eli": s.eli_token, "fer": s.fer_token, "gil": s.gil_token, "hugo": s.hugo_token, "iris": s.iris_token,
        },
    });
    println!("{out}");
    Ok(())
}
