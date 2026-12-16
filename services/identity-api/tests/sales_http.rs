//! Flujo HTTP de Ventas → Obra → Explosión de Insumos.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use identity_api::{router, AppState};
use mh_core::CompanyId;
use mh_db::testing::TestDb;
use serde_json::{json, Value};
use tower::ServiceExt;

type R = anyhow::Result<()>;

async fn req(
    db: &TestDb,
    method: Method,
    path: &str,
    token: &str,
    company: CompanyId,
    body: Option<Value>,
) -> anyhow::Result<(StatusCode, Value)> {
    let mut b = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .header("x-company-id", company.to_string());
    let body = match body {
        Some(v) => {
            b = b.header("content-type", "application/json");
            Body::from(serde_json::to_vec(&v)?)
        }
        None => Body::empty(),
    };
    let res = router(AppState::new(db.app.clone(), None))
        .oneshot(b.body(body)?)
        .await?;
    let status = res.status();
    let bytes = res.into_body().collect().await?.to_bytes();
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

#[tokio::test]
async fn quotation_to_project_to_explosion() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (st, customers) = req(
        &db,
        Method::GET,
        "/api/v1/parties",
        &s.ana_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let cust = customers[0]["id"].clone();

    // Decimales como número JSON → rechazado.
    let (st, _) = req(
        &db,
        Method::POST,
        "/api/v1/sales/orders",
        &s.ana_token,
        s.mh,
        Some(json!({
            "customer_id": cust, "nombre_proyecto_obra": "Tienda 1234",
            "lines": [{"description": "Obra", "quantity": 1, "unit_price": 10.5}]
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    let (st, o) = req(
        &db,
        Method::POST,
        "/api/v1/sales/orders",
        &s.ana_token,
        s.mh,
        Some(json!({
            "customer_id": cust, "nombre_proyecto_obra": "Tienda 1234", "folio_oc_cliente": "OC-1",
            "lines": [{"description": "Obra civil", "quantity": "2", "unit_price": "12500.00"}]
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{o}");
    assert_eq!(o["folio"], "S00002");
    assert_eq!(o["status"], "quotation");
    assert_eq!(o["amount_total"], "29000.000000");
    let id = o["id"].as_str().unwrap_or_default().to_string();

    // Versión obsoleta → 409; correcta → OV.
    let path = format!("/api/v1/sales/orders/{id}/actions");
    let (st, _) = req(
        &db,
        Method::POST,
        &path,
        &s.ana_token,
        s.mh,
        Some(json!({"action":"confirm","row_version": 0})),
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, o) = req(
        &db,
        Method::POST,
        &path,
        &s.ana_token,
        s.mh,
        Some(json!({"action":"confirm","row_version": o["row_version"]})),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(o["status"], "sale_order");

    // Beto (operaciones) crea la obra ligada a la OV.
    let (st, p) = req(
        &db,
        Method::POST,
        "/api/v1/projects",
        &s.beto_token,
        s.mh,
        Some(json!({
            "name": "Tienda 1234", "sales_order_id": id, "stage": "wm_activas"
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{p}");
    let pid = p["id"].as_str().unwrap_or_default().to_string();

    // Beto agrega partidas sin costo; si manda costo → 403.
    let lines = format!("/api/v1/projects/{pid}/budget-lines");
    let (st, _) = req(
        &db,
        Method::POST,
        &lines,
        &s.beto_token,
        s.mh,
        Some(json!({
            "description": "Block 15x20", "unit": "pza", "quantity": "500", "unit_cost": "12.40"
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = req(
        &db,
        Method::POST,
        &lines,
        &s.beto_token,
        s.mh,
        Some(json!({
            "description": "Block 15x20", "unit": "pza", "quantity": "500"
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let (_, e_beto) = req(&db, Method::GET, &lines, &s.beto_token, s.mh, None).await?;
    assert_eq!(e_beto["costs_visible"], false);
    assert_eq!(e_beto["lines"][0]["unit_cost"], Value::Null);
    assert_eq!(e_beto["lines"][0]["quantity"], "500.000000");
    let (_, e_ana) = req(&db, Method::GET, &lines, &s.ana_token, s.mh, None).await?;
    assert_eq!(e_ana["costs_visible"], true);
    assert_eq!(
        e_ana["lines"][0]["unit_cost"]
            .as_str()
            .and_then(|v| v.parse::<rust_decimal::Decimal>().ok()),
        Some(rust_decimal::Decimal::ZERO)
    );

    // El listado de obras tampoco filtra costos a Operaciones.
    let (_, list) = req(
        &db,
        Method::GET,
        "/api/v1/projects",
        &s.beto_token,
        s.mh,
        None,
    )
    .await?;
    assert!(list
        .as_array()
        .into_iter()
        .flatten()
        .all(|p| p["budget_total"].is_null()));

    // Kanban.
    let (st, _) = req(
        &db,
        Method::PATCH,
        &format!("/api/v1/projects/{pid}/stage"),
        &s.beto_token,
        s.mh,
        Some(json!({"stage": "terminadas_walmart", "row_version": 1})),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn other_company_ids_return_404_and_roles_403() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (_, mjgv_orders) = req(
        &db,
        Method::GET,
        "/api/v1/sales/orders",
        &s.ana_token,
        s.mjgv,
        None,
    )
    .await?;
    let mjgv_order = mjgv_orders[0]["id"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let (_, mjgv_projects) = req(
        &db,
        Method::GET,
        "/api/v1/projects",
        &s.ana_token,
        s.mjgv,
        None,
    )
    .await?;
    let mjgv_project = mjgv_projects[0]["id"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    // Con la empresa activa MH, los ids de MJGV no existen.
    let (st, _) = req(
        &db,
        Method::GET,
        &format!("/api/v1/sales/orders/{mjgv_order}"),
        &s.ana_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = req(
        &db,
        Method::GET,
        &format!("/api/v1/projects/{mjgv_project}/budget-lines"),
        &s.ana_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = req(
        &db,
        Method::POST,
        &format!("/api/v1/sales/orders/{mjgv_order}/actions"),
        &s.ana_token,
        s.mh,
        Some(json!({"action":"cancel","row_version":1})),
    )
    .await?;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // En MJGV Ana es operaciones: no crea cotizaciones.
    let (_, cust) = req(
        &db,
        Method::GET,
        "/api/v1/parties",
        &s.ana_token,
        s.mjgv,
        None,
    )
    .await?;
    let (st, _) = req(
        &db,
        Method::POST,
        "/api/v1/sales/orders",
        &s.ana_token,
        s.mjgv,
        Some(json!({
            "customer_id": cust[0]["id"], "nombre_proyecto_obra": "X", "lines": []
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::FORBIDDEN);
    db.drop().await;
    Ok(())
}
