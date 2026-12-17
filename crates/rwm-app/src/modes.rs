//! Game and Work modes: for a while, switch to a chosen power plan and stop the services the
//! user picked; turning the mode off puts every one of them back. Turning a mode on is one
//! journal session (virtual targets for the power plan and each service), so turning it off is
//! that session's undo, and History shows and can undo it like any other change.

use crate::tools::SvcRow;
use crate::ui::{ModeCard, ModeChip, PickRow};
use rwm_core::RegData;
use rwm_core::journal::Change;
use rwm_core::policy::{is_protected_service, power_scheme_target, service_running_target};
use rwm_win::power::Plan;
use rwm_win::services::Status;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Game,
    Work,
}

impl Kind {
    pub const ALL: [Kind; 2] = [Kind::Game, Kind::Work];

    pub fn index(self) -> i32 {
        match self {
            Kind::Game => 0,
            Kind::Work => 1,
        }
    }

    pub fn from_index(i: i32) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.index() == i)
    }

    /// The journal's tweak id for this mode's changes (not a catalog tweak).
    pub fn id(self) -> &'static str {
        match self {
            Kind::Game => "mode.game",
            Kind::Work => "mode.work",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Kind::Game => l!("وضع الألعاب", "Game mode"),
            Kind::Work => l!("وضع العمل", "Work mode"),
        }
    }
}

/// What one mode changes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Setup {
    /// The plan to switch to (GUID); None keeps the current plan.
    #[serde(default)]
    pub scheme: Option<String>,
    /// Service names to stop while the mode is on.
    #[serde(default)]
    pub services: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Active {
    pub kind: Kind,
    /// The journal session that turned it on; turning off undoes it.
    pub session: String,
    pub at: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Saved {
    #[serde(default)]
    pub game: Option<Setup>,
    #[serde(default)]
    pub work: Option<Setup>,
    #[serde(default)]
    pub active: Option<Active>,
}

fn path() -> std::path::PathBuf {
    crate::journal_dir().with_file_name("modes.json")
}

#[derive(Default)]
pub struct Modes {
    pub saved: Saved,
    pub plans: Vec<Plan>,
    /// The mode whose services are being picked.
    pub picking: Option<Kind>,
    /// A mode was still on when the app started: Home offers to put everything back.
    pub carried: bool,
}

impl Modes {
    pub fn load() -> Self {
        let saved: Saved = std::fs::read(path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let carried = saved.active.is_some();
        Self {
            saved,
            plans: Vec::new(),
            picking: None,
            carried,
        }
    }

    pub fn save(&self) {
        let p = path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(b) = serde_json::to_vec_pretty(&self.saved) {
            let _ = std::fs::write(p, b);
        }
    }

    pub fn load_plans(&mut self) {
        self.plans = rwm_win::power::plans().unwrap_or_default();
    }

    /// A mode's setup; before the user changes it, a sensible plan and no services.
    pub fn setup(&self, k: Kind) -> Setup {
        let saved = match k {
            Kind::Game => &self.saved.game,
            Kind::Work => &self.saved.work,
        };
        saved.clone().unwrap_or_else(|| {
            let has = |g: &str| self.plans.iter().any(|p| p.guid == g);
            let scheme = match k {
                Kind::Game if has(rwm_win::power::ULTIMATE) => {
                    Some(rwm_win::power::ULTIMATE.to_string())
                }
                Kind::Game if has(rwm_win::power::HIGH_PERFORMANCE) => {
                    Some(rwm_win::power::HIGH_PERFORMANCE.to_string())
                }
                Kind::Work if has(rwm_win::power::BALANCED) => {
                    Some(rwm_win::power::BALANCED.to_string())
                }
                _ => None,
            };
            Setup {
                scheme,
                services: Vec::new(),
            }
        })
    }

    pub fn set_setup(&mut self, k: Kind, s: Setup) {
        match k {
            Kind::Game => self.saved.game = Some(s),
            Kind::Work => self.saved.work = Some(s),
        }
        self.save();
    }

    pub fn set_plan(&mut self, k: Kind, guid: &str) {
        let mut s = self.setup(k);
        s.scheme = (!guid.is_empty()).then(|| guid.to_string());
        self.set_setup(k, s);
    }

    pub fn toggle_service(&mut self, k: Kind, name: &str) {
        let mut s = self.setup(k);
        toggle_name(&mut s.services, name);
        self.set_setup(k, s);
    }

    /// The mode that is on now, if any.
    pub fn active(&self) -> Option<Kind> {
        self.saved.active.as_ref().map(|a| a.kind)
    }

    /// Forget the active mode when its session was undone elsewhere (from History).
    pub fn sync(&mut self, journal: &rwm_core::journal::Journal) {
        let undone = self.saved.active.as_ref().is_some_and(|a| {
            !a.session.is_empty()
                && journal
                    .load(&a.session)
                    .map(|s| s.undone_by.is_some())
                    .unwrap_or(true)
        });
        if undone {
            self.saved.active = None;
            self.carried = false;
            self.save();
        }
    }

    pub fn cards(&self, services: Option<&[SvcRow]>, busy: bool, now: u64) -> Vec<ModeCard> {
        Kind::ALL
            .into_iter()
            .map(|k| {
                let s = self.setup(k);
                let on = self.active() == Some(k);
                let name_of = |n: &str| services.and_then(|l| l.iter().find(|r| r.s.name.eq_ignore_ascii_case(n))).map(|r| r.s.display.clone()).unwrap_or_else(|| n.to_string());
                let mut chips = vec![ModeChip { id: "".into(), label: l!("بلا تغيير", "Keep current").into(), selected: s.scheme.is_none() }];
                chips.extend(self.plans.iter().map(|p| ModeChip { id: p.guid.clone().into(), label: p.name.clone().into(), selected: s.scheme.as_deref() == Some(&p.guid) }));
                let services_line = if s.services.is_empty() {
                    l!("لا تتوقف أي خدمة.", "No services are stopped.").to_string()
                } else {
                    s.services.iter().map(|n| name_of(n)).collect::<Vec<_>>().join(crate::lang::comma())
                };
                ModeCard {
                    kind: k.index(),
                    title: k.title().into(),
                    desc: match k {
                        Kind::Game => l!("أداء أعلى وخدمات أقل في الخلفية أثناء اللعب.", "More performance and fewer background services while you play."),
                        Kind::Work => l!("خطة طاقة هادئة وتوقف ما يشتّتك من خدمات أثناء العمل.", "A calm power plan, and the services you don't need stopped while you work."),
                    }
                    .into(),
                    glyph: match k {
                        Kind::Game => "\u{E7FC}",
                        Kind::Work => "\u{E821}",
                    }
                    .into(),
                    on,
                    status: if on {
                        lf!("يعمل. شُغّل {}", "On. Turned on {}", crate::ui::ago_ar(self.saved.active.as_ref().map(|a| a.at).unwrap_or(now)))
                    } else {
                        l!("متوقف", "Off").to_string()
                    }
                    .into(),
                    action: if on { l!("أوقف وأعد كل شيء", "Turn off and restore") } else { l!("شغّل", "Turn on") }.into(),
                    // stopping and starting services asks Windows for permission
                    admin: !s.services.is_empty() && !rwm_win::process::is_elevated(),
                    plans: slint::ModelRc::new(slint::VecModel::from(chips)),
                    services: services_line.into(),
                    service_count: s.services.len() as i32,
                    picking: self.picking == Some(k),
                    enabled: !busy && !on,
                    can_toggle: !busy,
                }
            })
            .collect()
    }

    /// The services the picker offers: running now or already chosen, never one Windows needs.
    pub fn pick_rows(&self, services: &[SvcRow]) -> Vec<PickRow> {
        let Some(k) = self.picking else {
            return Vec::new();
        };
        let chosen = self.setup(k).services;
        let is_chosen = |n: &str| chosen.iter().any(|c| c.eq_ignore_ascii_case(n));
        let mut rows: Vec<_> = services
            .iter()
            .filter(|r| pickable(r) && (r.s.status == Status::Running || is_chosen(&r.s.name)))
            .map(|r| PickRow {
                name: r.s.name.clone().into(),
                label: r.s.display.clone().into(),
                detail: if r.third_party {
                    l!("من شركة أخرى", "Third-party").into()
                } else {
                    r.s.name.clone().into()
                },
                on: is_chosen(&r.s.name),
            })
            .collect();
        // chosen first, then by name
        rows.sort_by_key(|r| (!r.on, r.label.to_lowercase()));
        rows
    }
}

/// The changes that turn a mode on: switch the plan, stop the chosen services that run.
/// Read at the moment it is turned on (after any other mode was turned off).
pub fn changes(k: Kind, s: &Setup) -> Vec<Change> {
    let mut out = Vec::new();
    if let Some(g) = &s.scheme
        && rwm_win::power::active().ok().as_deref() != Some(g.as_str())
    {
        out.push(Change {
            tweak: k.id().into(),
            target: power_scheme_target(),
            before: None,
            after: Some(RegData::Sz(g.clone())),
        });
    }
    for n in &s.services {
        if pickable_name(n) && rwm_win::services::running(n).ok().flatten() == Some(true) {
            out.push(Change {
                tweak: k.id().into(),
                target: service_running_target(n),
                before: None,
                after: Some(RegData::Dword(0)),
            });
        }
    }
    out
}

/// Add a service to the list, or take it out; a protected service is never added.
fn toggle_name(list: &mut Vec<String>, name: &str) {
    if let Some(i) = list.iter().position(|n| n.eq_ignore_ascii_case(name)) {
        list.remove(i);
    } else if pickable_name(name) {
        list.push(name.to_string());
        list.sort_by_key(|n| n.to_lowercase());
    }
}

fn pickable_name(n: &str) -> bool {
    rwm_core::policy::valid_service_name(n) && !is_protected_service(n)
}

fn pickable(r: &SvcRow) -> bool {
    pickable_name(&r.s.name) && !r.s.per_user
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_services_are_never_offered() {
        let mut list = Vec::new();
        toggle_name(&mut list, "RpcSs");
        toggle_name(&mut list, "Spooler");
        assert_eq!(list, vec!["Spooler".to_string()]);
        toggle_name(&mut list, "spooler");
        assert!(list.is_empty());
        toggle_name(&mut list, r"..\Spooler");
        assert!(list.is_empty());
    }

    #[test]
    fn indexes_round_trip() {
        for k in Kind::ALL {
            assert_eq!(Kind::from_index(k.index()), Some(k));
        }
        assert_eq!(Kind::from_index(7), None);
    }
}
