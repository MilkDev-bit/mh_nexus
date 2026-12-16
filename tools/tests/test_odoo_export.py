"""Conversión del exportador de Odoo (sin red)."""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import odoo_export as ox  # noqa: E402


def test_decimals_never_float():
    assert ox.dec(58000.0) == "58000.00"
    assert ox.dec(0.1 + 0.2) == "0.30"
    assert ox.dec(1.005, 2) in ("1.00", "1.01")  # el flotante ya viene impreciso: se redondea, no se arrastra
    assert ox.dec(False) == "0.00"
    assert ox.dec(-0.0) == "0.00"
    assert ox.dec(12.5, 6) == "12.500000"


def test_tax_rate_ignores_retentions():
    assert ox.tax_rate([{"amount": 16.0, "amount_type": "percent"}]) == "0.16"
    assert ox.tax_rate([{"amount": 16.0, "amount_type": "percent"},
                        {"amount": -10.6667, "amount_type": "percent"}]) == "0.16"
    assert ox.tax_rate([]) == "0"
    assert ox.tax_rate([{"amount": 8, "amount_type": "percent"}]) == "0.08"


def test_order_line_applies_discount():
    line = ox.order_line({"name": "Servicio", "product_uom_qty": 2.0, "price_unit": 1000.0,
                          "discount": 10.0, "product_uom": [1, "Unidad"]},
                         [{"amount": 16.0, "amount_type": "percent"}])
    assert line == {"description": "Servicio", "unit": "Unidad", "quantity": "2.000000",
                    "unit_price": "900.000000", "tax_rate": "0.16"}


def test_invoice_and_many2one():
    inv = ox.invoice({"id": 9, "name": "INV/1", "move_type": "out_refund", "state": "posted",
                      "partner_id": [7, "Cliente"], "invoice_date": "2026-01-02",
                      "currency_id": [33, "MXN"], "amount_untaxed": -100.0, "amount_tax": -16.0,
                      "amount_total": -116.0, "amount_residual": 0.0, "payment_state": "paid",
                      "l10n_mx_edi_cfdi_uuid": False, "x_studio_proyecto": [30, "Obra"]})
    assert inv["partner_odoo_id"] == 7
    assert inv["amount_total"] == "116.00"
    assert inv["cfdi_uuid"] is None
    assert inv["project_odoo_id"] == 30


def test_partner_ranks():
    p = ox.partner({"id": 1, "name": "A", "vat": " CFI010101AB1 ", "customer_rank": 1, "supplier_rank": 0,
                    "zip": False})
    assert p["vat"] == "CFI010101AB1" and p["customer"] and not p["supplier"] and p["zip"] is None
