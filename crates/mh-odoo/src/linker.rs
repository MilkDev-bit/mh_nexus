//! Enlazador de obras (Project Linker).
//!
//! Propone a qué obra pertenece cada orden, factura y gasto migrado, en
//! este orden de preferencia:
//! 1. `campo_proyecto` (alta): el campo de Studio `x_studio_proyecto`.
//! 2. `folio_orden` (alta): el folio S00xxx de la orden ligada a una obra.
//! 3. `nombre_exacto` (media): `x_studio_nombre_del_proyectoobra` igual al
//!    nombre de la obra (sin acentos, mayúsculas ni signos).
//! 4. `nombre_parecido` (baja): un nombre contiene al otro, sin empates.
//!
//! El admin revisa la vista previa y corrige antes de confirmar.

use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// Obra que viene en el mismo paquete (id de Odoo).
    Staged(i64),
    /// Obra que ya existe en Nexus.
    Existing(Uuid),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Link {
    pub target: Target,
    pub method: &'static str,
    pub confidence: &'static str,
}

#[derive(Debug, Clone)]
pub struct KnownProject {
    pub target: Target,
    pub name: String,
    /// Id de Odoo de la obra (paquete u `odoo_ref` en Nexus).
    pub odoo_id: Option<i64>,
    /// Orden de venta ligada: id de Odoo (paquete) o folio (Nexus).
    pub order_odoo_id: Option<i64>,
    pub order_folio: Option<String>,
}

pub struct Linker {
    projects: Vec<KnownProject>,
    /// folio de orden → id de Odoo de la orden (paquete).
    order_by_folio: HashMap<String, i64>,
}

/// Minúsculas, sin acentos, solo letras y dígitos separados por un espacio.
pub fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            c => c,
        };
        if c.is_ascii_alphanumeric() {
            if space && !out.is_empty() {
                out.push(' ');
            }
            out.push(c);
            space = false;
        } else {
            space = true;
        }
    }
    out
}

impl Linker {
    pub fn new(projects: Vec<KnownProject>, order_by_folio: HashMap<String, i64>) -> Self {
        Self {
            projects,
            order_by_folio,
        }
    }

    fn by_odoo_id(&self, id: i64) -> Option<Target> {
        self.projects
            .iter()
            .find(|p| p.odoo_id == Some(id))
            .map(|p| p.target)
    }

    fn by_order(&self, order_odoo_id: Option<i64>, folio: Option<&str>) -> Option<Target> {
        self.projects
            .iter()
            .find(|p| {
                (order_odoo_id.is_some() && p.order_odoo_id == order_odoo_id)
                    || (folio.is_some() && p.order_folio.as_deref() == folio)
            })
            .map(|p| p.target)
    }

    fn by_name(&self, name: &str) -> Option<Link> {
        let n = normalize(name);
        if n.len() < 3 {
            return None;
        }
        let exact: Vec<_> = self
            .projects
            .iter()
            .filter(|p| normalize(&p.name) == n)
            .collect();
        if exact.len() == 1 {
            return Some(Link {
                target: exact[0].target,
                method: "nombre_exacto",
                confidence: "media",
            });
        }
        if !exact.is_empty() || n.len() < 6 {
            return None;
        }
        let similar: Vec<_> = self
            .projects
            .iter()
            .filter(|p| {
                let pn = normalize(&p.name);
                pn.len() >= 6 && (pn.contains(&n) || n.contains(&pn))
            })
            .collect();
        (similar.len() == 1).then(|| Link {
            target: similar[0].target,
            method: "nombre_parecido",
            confidence: "baja",
        })
    }

    /// `project_odoo_id`: campo de Studio; `order`: (id de Odoo, folio) de la
    /// orden relacionada; `name`: nombre de obra capturado en el documento.
    pub fn link(
        &self,
        project_odoo_id: Option<i64>,
        order: (Option<i64>, Option<&str>),
        name: Option<&str>,
    ) -> Option<Link> {
        if let Some(t) = project_odoo_id.and_then(|id| self.by_odoo_id(id)) {
            return Some(Link {
                target: t,
                method: "campo_proyecto",
                confidence: "alta",
            });
        }
        let order_id = order
            .0
            .or_else(|| order.1.and_then(|f| self.order_by_folio.get(f).copied()));
        if let Some(t) = self.by_order(order_id, order.1) {
            return Some(Link {
                target: t,
                method: "folio_orden",
                confidence: "alta",
            });
        }
        name.and_then(|n| self.by_name(n))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linker() -> (Linker, Uuid) {
        let existing = Uuid::new_v4();
        let projects = vec![
            KnownProject {
                target: Target::Staged(10),
                name: "Remodelación Tienda Apodaca".into(),
                odoo_id: Some(10),
                order_odoo_id: Some(500),
                order_folio: None,
            },
            KnownProject {
                target: Target::Staged(11),
                name: "Bodega Santa Catarina".into(),
                odoo_id: Some(11),
                order_odoo_id: None,
                order_folio: None,
            },
            KnownProject {
                target: Target::Existing(existing),
                name: "Planta Escobedo".into(),
                odoo_id: None,
                order_odoo_id: None,
                order_folio: Some("S00777".into()),
            },
        ];
        let folios = HashMap::from([("S00050".to_string(), 500)]);
        (Linker::new(projects, folios), existing)
    }

    #[test]
    fn normalizes_accents_and_signs() {
        assert_eq!(
            normalize("  REMODELACIÓN — Tienda, Apodaca "),
            "remodelacion tienda apodaca"
        );
        assert_eq!(normalize("Ñandú #3"), "nandu 3");
    }

    #[test]
    fn prefers_explicit_field_then_folio_then_name() {
        let (l, existing) = linker();
        let a = l
            .link(Some(11), (Some(500), None), Some("Planta Escobedo"))
            .expect("link");
        assert_eq!((a.target, a.method), (Target::Staged(11), "campo_proyecto"));
        let b = l.link(None, (None, Some("S00050")), None).expect("link");
        assert_eq!(
            (b.target, b.method, b.confidence),
            (Target::Staged(10), "folio_orden", "alta")
        );
        let c = l.link(None, (None, Some("S00777")), None).expect("link");
        assert_eq!(c.target, Target::Existing(existing));
        let d = l
            .link(None, (None, None), Some("remodelacion tienda APODACA"))
            .expect("link");
        assert_eq!((d.method, d.confidence), ("nombre_exacto", "media"));
        let e = l.link(
            None,
            (None, None),
            Some("Obra Bodega Santa Catarina fase 2"),
        );
        assert_eq!(e.map(|x| x.method), Some("nombre_parecido"));
    }

    #[test]
    fn no_guess_when_ambiguous_or_short() {
        let (l, _) = linker();
        assert_eq!(l.link(Some(999), (None, None), Some("ab")), None);
        // "tienda" no basta y "a" es muy corto.
        assert_eq!(l.link(None, (None, None), Some("a")), None);
        assert_eq!(
            l.link(None, (None, Some("S09999")), Some("Otra obra distinta")),
            None
        );
    }
}
