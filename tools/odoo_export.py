#!/usr/bin/env python3
"""Exporta una razón social de Odoo al paquete `mh-odoo-v1` para MH Nexus.

Se ejecuta en TU equipo, con TU usuario de Odoo (solo lectura). Las
credenciales salen de variables de entorno y nunca se escriben en el
paquete ni en pantalla:

    ODOO_URL=https://tu-odoo.example  ODOO_DB=base  ODOO_USER=correo \
    ODOO_API_KEY=...  ODOO_COMPANY_ID=1 \
    python3 tools/odoo_export.py paquete-mh.json

Luego sube `paquete-mh.json` en Nexus › Migración Odoo (como admin, con la
misma razón social activa).

Los campos de Odoo Studio cambian de una base a otra: revisa STUDIO abajo y
ajústalo a los nombres técnicos de tu Odoo (Ajustes › Técnico › Campos). Si
un campo no existe, el script avisa y lo deja vacío.

Importes: XML-RPC entrega flotantes; aquí se convierten a decimales exactos
redondeados a 2 posiciones (cantidades a 6) antes de escribir el paquete.
"""

from __future__ import annotations

import json
import os
import sys
import xmlrpc.client
from datetime import datetime, timezone
from decimal import ROUND_HALF_UP, Decimal

FORMAT = "mh-odoo-v1"

# Nombres técnicos de Odoo Studio (AJÚSTALOS a tu base).
STUDIO = {
    "budget_model": "x_project_project_line_eb8db",
    "budget_project": "x_project_id",
    "budget_sequence": "x_studio_sequence",
    "budget_description": "x_name",
    "budget_unit": "x_studio_unit",
    "budget_quantity": "x_studio_quantity",
    "budget_unit_cost": "x_studio_unit_cost",
    "project_ref": "x_studio_proyecto",
    "project_name": "x_studio_nombre_del_proyectoobra",
}


# ---------------------------------------------------------------------------
# Conversión (sin red; probada en tools/tests)
# ---------------------------------------------------------------------------

def dec(value, places: int = 2) -> str:
    """Flotante/entero/cadena de Odoo → cadena decimal exacta."""
    if value is None or value is False:
        value = 0
    q = Decimal(1).scaleb(-places)
    d = Decimal(str(value)).quantize(q, rounding=ROUND_HALF_UP)
    if d == 0:
        d = abs(d)
    return format(d, "f")


def m2o_id(value):
    """Many2one de XML-RPC: [id, "nombre"] o False."""
    return value[0] if isinstance(value, (list, tuple)) and value else None


def m2o_name(value):
    return value[1] if isinstance(value, (list, tuple)) and len(value) > 1 else None


def text(value):
    return value.strip() if isinstance(value, str) and value.strip() else None


def tax_rate(taxes: list[dict]) -> str:
    """Suma de impuestos trasladados en porcentaje (las retenciones, que son
    negativas, no cuentan). Devuelve la tasa como fracción: "0.16"."""
    pct = sum(Decimal(str(t.get("amount") or 0)) for t in taxes
              if t.get("amount_type") == "percent" and (t.get("amount") or 0) > 0)
    return format((pct / 100).normalize(), "f") if pct else "0"


def partner(r: dict) -> dict:
    return {
        "odoo_id": r["id"],
        "name": r.get("name") or "",
        "vat": text(r.get("vat")),
        "fiscal_regime": text(r.get("l10n_mx_edi_fiscal_regime")),
        "zip": text(r.get("zip")),
        "customer": (r.get("customer_rank") or 0) > 0,
        "supplier": (r.get("supplier_rank") or 0) > 0,
    }


def budget_line(r: dict) -> dict:
    s = STUDIO
    return {
        "sequence": r.get(s["budget_sequence"]) or None,
        "description": text(r.get(s["budget_description"])) or "",
        "unit": text(m2o_name(r.get(s["budget_unit"])) or r.get(s["budget_unit"])),
        "quantity": dec(r.get(s["budget_quantity"]), 6),
        "unit_cost": dec(r.get(s["budget_unit_cost"]), 6),
    }


def project(r: dict, lines: list[dict]) -> dict:
    return {
        "odoo_id": r["id"],
        "name": r.get("name") or "",
        "stage": m2o_name(r.get("stage_id")),
        "active": bool(r.get("active", True)),
        "sale_order_odoo_id": m2o_id(r.get("sale_order_id")),
        "lines": lines,
    }


def order_line(r: dict, taxes: list[dict]) -> dict:
    price = Decimal(str(r.get("price_unit") or 0))
    discount = Decimal(str(r.get("discount") or 0))
    if discount:
        price = price * (100 - discount) / 100
    return {
        "description": text(r.get("name")) or "",
        "unit": m2o_name(r.get("product_uom")),
        "quantity": dec(r.get("product_uom_qty"), 6),
        "unit_price": dec(price, 6),
        "tax_rate": tax_rate(taxes),
    }


def sale_order(r: dict, lines: list[dict]) -> dict:
    s = STUDIO
    date = r.get("date_order")
    return {
        "odoo_id": r["id"],
        "name": r.get("name") or "",
        "partner_odoo_id": m2o_id(r.get("partner_id")),
        "state": r.get("state") or "draft",
        "date": date[:10] if isinstance(date, str) else None,
        "currency": m2o_name(r.get("currency_id")) or "MXN",
        "client_order_ref": text(r.get("client_order_ref")),
        "project_name": text(r.get(s["project_name"])),
        "project_odoo_id": m2o_id(r.get(s["project_ref"])),
        "lines": lines,
    }


def invoice(r: dict) -> dict:
    s = STUDIO
    return {
        "odoo_id": r["id"],
        "name": r.get("name") or "",
        "move_type": r.get("move_type"),
        "state": r.get("state"),
        "partner_odoo_id": m2o_id(r.get("partner_id")),
        "invoice_date": r.get("invoice_date") or r.get("date"),
        "currency": m2o_name(r.get("currency_id")) or "MXN",
        "amount_untaxed": dec(abs(r.get("amount_untaxed") or 0)),
        "amount_tax": dec(abs(r.get("amount_tax") or 0)),
        "amount_total": dec(abs(r.get("amount_total") or 0)),
        "amount_residual": dec(abs(r.get("amount_residual") or 0)),
        "payment_state": r.get("payment_state") or "not_paid",
        "cfdi_uuid": text(r.get("l10n_mx_edi_cfdi_uuid")),
        "cfdi_usage": text(r.get("l10n_mx_edi_usage")),
        "invoice_origin": text(r.get("invoice_origin")),
        "project_odoo_id": m2o_id(r.get(s["project_ref"])),
        "project_name": text(r.get(s["project_name"])),
    }


def expense(r: dict) -> dict:
    s = STUDIO
    total = r.get("total_amount_currency", r.get("total_amount"))
    return {
        "odoo_id": r["id"],
        "name": r.get("name") or "",
        "date": r.get("date"),
        "employee": m2o_name(r.get("employee_id")),
        "total_amount": dec(total),
        "currency": m2o_name(r.get("currency_id")) or "MXN",
        "state": r.get("state") or "",
        "project_odoo_id": m2o_id(r.get(s["project_ref"])),
        "project_name": text(r.get(s["project_name"])),
    }


# ---------------------------------------------------------------------------
# Lectura por XML-RPC
# ---------------------------------------------------------------------------

class Odoo:
    def __init__(self, url: str, db: str, user: str, key: str):
        self.db, self.key = db, key
        common = xmlrpc.client.ServerProxy(f"{url}/xmlrpc/2/common", allow_none=True)
        self.uid = common.authenticate(db, user, key, {})
        if not self.uid:
            raise SystemExit("Odoo rechazó el usuario o la API key")
        self.models = xmlrpc.client.ServerProxy(f"{url}/xmlrpc/2/object", allow_none=True)
        self._fields: dict[str, set[str]] = {}

    def call(self, model, method, *args, **kw):
        return self.models.execute_kw(self.db, self.uid, self.key, model, method, list(args), kw)

    def fields(self, model: str) -> set[str]:
        if model not in self._fields:
            self._fields[model] = set(self.call(model, "fields_get", attributes=["type"]))
        return self._fields[model]

    def read(self, model: str, domain: list, wanted: list[str]) -> list[dict]:
        have = self.fields(model)
        missing = [f for f in wanted if f not in have]
        if missing:
            print(f"aviso: {model} no tiene {', '.join(missing)} (se deja vacío)", file=sys.stderr)
        fields = [f for f in wanted if f in have]
        out, offset = [], 0
        while True:
            page = self.call(model, "search_read", domain, fields=fields, limit=500, offset=offset,
                             order="id", context={"active_test": False})
            out.extend(page)
            if len(page) < 500:
                return out
            offset += 500


def export(o: Odoo, company_id: int) -> dict:
    s = STUDIO
    by_company = [("company_id", "=", company_id)]
    (company,) = o.call("res.company", "read", [company_id], fields=["vat"])

    budget_raw = o.read(s["budget_model"], [], [s[k] for k in s if k.startswith("budget_") and k != "budget_model"])
    lines_by_project: dict[int, list] = {}
    for r in budget_raw:
        pid = m2o_id(r.get(s["budget_project"]))
        if pid:
            lines_by_project.setdefault(pid, []).append(budget_line(r))

    projects = [project(r, lines_by_project.get(r["id"], []))
                for r in o.read("project.project", by_company, ["name", "stage_id", "active", "sale_order_id"])]

    orders_raw = o.read("sale.order", by_company, ["name", "partner_id", "state", "date_order", "currency_id",
                                                    "client_order_ref", s["project_name"], s["project_ref"]])
    order_ids = [r["id"] for r in orders_raw]
    line_raw = o.read("sale.order.line", [("order_id", "in", order_ids), ("display_type", "=", False)],
                      ["order_id", "name", "product_uom_qty", "price_unit", "discount", "tax_id", "product_uom"])
    tax_ids = sorted({t for r in line_raw for t in (r.get("tax_id") or [])})
    taxes = {t["id"]: t for t in o.read("account.tax", [("id", "in", tax_ids)], ["amount", "amount_type"])}
    lines_by_order: dict[int, list] = {}
    for r in line_raw:
        lines_by_order.setdefault(m2o_id(r["order_id"]), []).append(
            order_line(r, [taxes[t] for t in r.get("tax_id") or [] if t in taxes]))
    orders = [sale_order(r, lines_by_order.get(r["id"], [])) for r in orders_raw]

    invoices = [invoice(r) for r in o.read(
        "account.move",
        by_company + [("move_type", "in", ["out_invoice", "out_refund", "in_invoice", "in_refund"]),
                      ("state", "in", ["posted", "cancel"])],
        ["name", "move_type", "state", "partner_id", "invoice_date", "date", "currency_id", "amount_untaxed",
         "amount_tax", "amount_total", "amount_residual", "payment_state", "l10n_mx_edi_cfdi_uuid",
         "l10n_mx_edi_usage", "invoice_origin", s["project_ref"], s["project_name"]])]

    expenses = [expense(r) for r in o.read(
        "hr.expense", by_company,
        ["name", "date", "employee_id", "total_amount", "total_amount_currency", "currency_id", "state",
         s["project_ref"], s["project_name"]])]

    used = {x["partner_odoo_id"] for x in orders + invoices if x["partner_odoo_id"]}
    partners = [partner(r) for r in o.read(
        "res.partner", ["|", ("id", "in", sorted(used)), "&", ("company_id", "in", [company_id, False]),
                        "|", ("customer_rank", ">", 0), ("supplier_rank", ">", 0)],
        ["name", "vat", "l10n_mx_edi_fiscal_regime", "zip", "customer_rank", "supplier_rank"])]

    return {
        "format": FORMAT,
        "company_vat": (company.get("vat") or "").strip().upper(),
        "exported_at": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "partners": partners,
        "projects": projects,
        "sale_orders": orders,
        "invoices": invoices,
        "expenses": expenses,
    }


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    env = {k: os.environ.get(k) for k in ("ODOO_URL", "ODOO_DB", "ODOO_USER", "ODOO_API_KEY", "ODOO_COMPANY_ID")}
    missing = [k for k, v in env.items() if not v]
    if missing:
        print(f"faltan variables: {', '.join(missing)}", file=sys.stderr)
        return 2
    o = Odoo(env["ODOO_URL"].rstrip("/"), env["ODOO_DB"], env["ODOO_USER"], env["ODOO_API_KEY"])
    pkg = export(o, int(env["ODOO_COMPANY_ID"]))
    with open(argv[1], "w", encoding="utf-8") as f:
        json.dump(pkg, f, ensure_ascii=False, indent=1)
    counts = {k: len(v) for k, v in pkg.items() if isinstance(v, list)}
    print(f"listo: {argv[1]} {counts}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
