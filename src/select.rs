//! Binary selection from `cargo metadata --no-deps` output.

use crate::util;
use serde::Deserialize;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Deserialize)]
pub struct Metadata {
    #[serde(default)]
    pub packages: Vec<Package>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Package {
    pub name: String,
    #[serde(default)]
    pub targets: Vec<Target>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Target {
    pub name: String,
    #[serde(default)]
    pub kind: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedBin {
    pub package: String,
    pub bin: String,
}

fn candidate_list(candidates: &[(String, String)]) -> String {
    if candidates.is_empty() {
        "(no bin targets found)".to_string()
    } else {
        candidates
            .iter()
            .map(|(p, b)| format!("{p}:{b}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Pure selection logic (unit-tested against fixture metadata JSON).
pub fn select_bin(
    metadata: &Metadata,
    bin: Option<&str>,
    package: Option<&str>,
) -> Result<SelectedBin, String> {
    let all_packages: Vec<&Package> = match package {
        Some(p) => {
            let found: Vec<&Package> = metadata
                .packages
                .iter()
                .filter(|pkg| pkg.name == p)
                .collect();
            if found.is_empty() {
                let names: Vec<&str> = metadata.packages.iter().map(|x| x.name.as_str()).collect();
                return Err(format!(
                    "package {p:?} not found in snapshot; available packages: {}",
                    if names.is_empty() {
                        "(none)".to_string()
                    } else {
                        names.join(", ")
                    }
                ));
            }
            found
        }
        None => metadata.packages.iter().collect(),
    };

    let mut candidates: Vec<(String, String)> = Vec::new();
    for pkg in &all_packages {
        for t in &pkg.targets {
            if t.kind.iter().any(|k| k == "bin") {
                candidates.push((pkg.name.clone(), t.name.clone()));
            }
        }
    }

    if let Some(b) = bin {
        if let Some((p, _)) = candidates.iter().find(|(_, name)| name == b) {
            return Ok(SelectedBin {
                package: p.clone(),
                bin: b.to_string(),
            });
        }
        return Err(format!(
            "bin {b:?} not found; available bin targets: {}",
            candidate_list(&candidates)
        ));
    }

    match candidates.len() {
        0 => Err(format!(
            "no bin targets in snapshot{}; use --bin to pick one of: {}",
            package
                .map(|p| format!(" (package {p:?})"))
                .unwrap_or_default(),
            candidate_list(&candidates)
        )),
        1 => {
            let (p, b) = candidates.into_iter().next().unwrap();
            Ok(SelectedBin { package: p, bin: b })
        }
        _ => {
            // Prefer a bin whose name equals its package name.
            let same_name: Vec<&(String, String)> =
                candidates.iter().filter(|(p, b)| p == b).collect();
            if same_name.len() == 1 {
                let (p, b) = same_name[0].clone();
                return Ok(SelectedBin { package: p, bin: b });
            }
            Err(format!(
                "multiple bin targets found; pass --bin (and --package if needed) to choose one. Candidates: {}",
                candidate_list(&candidates)
            ))
        }
    }
}

pub fn load_metadata(snapshot: &Path, verbose: bool) -> Result<Metadata, String> {
    let mut cmd = Command::new("cargo");
    cmd.arg("metadata")
        .arg("--no-deps")
        .arg("--format-version")
        .arg("1")
        .current_dir(snapshot);
    let out = util::run_checked(&mut cmd, verbose, "cargo metadata")
        .map_err(|e| format!("{e} (in {})", snapshot.display()))?;
    serde_json::from_slice(&out.stdout).map_err(|e| {
        format!(
            "parsing cargo metadata output from {}: {e}",
            snapshot.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(json: &str) -> Metadata {
        serde_json::from_str(json).unwrap()
    }

    const ONE_BIN: &str = r#"{"packages":[{"name":"only","targets":[
        {"name":"only","kind":["lib"],"crate_types":["lib"]},
        {"name":"only","kind":["bin"],"crate_types":["bin"]}
    ]}]}"#;

    const MULTI: &str = r#"{"packages":[
        {"name":"alpha","targets":[
            {"name":"alpha","kind":["bin"],"crate_types":["bin"]},
            {"name":"alpha-helper","kind":["bin"],"crate_types":["bin"]},
            {"name":"alpha","kind":["lib"],"crate_types":["lib"]}
        ]},
        {"name":"beta","targets":[
            {"name":"beta-tool","kind":["bin"],"crate_types":["bin"]},
            {"name":"beta","kind":["example"],"crate_types":["bin"]}
        ]}
    ]}"#;

    #[test]
    fn single_bin_is_picked() {
        let s = select_bin(&meta(ONE_BIN), None, None).unwrap();
        assert_eq!(
            s,
            SelectedBin {
                package: "only".into(),
                bin: "only".into()
            }
        );
    }

    #[test]
    fn multiple_bins_with_explicit_bin() {
        let s = select_bin(&meta(MULTI), Some("beta-tool"), None).unwrap();
        assert_eq!(s.package, "beta");
        assert_eq!(s.bin, "beta-tool");
    }

    #[test]
    fn multiple_bins_package_name_match_wins() {
        // alpha has bins alpha + alpha-helper; package==bin picks alpha.
        let s = select_bin(&meta(MULTI), None, None).unwrap();
        assert_eq!(
            s,
            SelectedBin {
                package: "alpha".into(),
                bin: "alpha".into()
            }
        );
    }

    #[test]
    fn multiple_bins_no_selector_and_no_name_match_errors_with_list() {
        let m = meta(
            r#"{"packages":[
                {"name":"p1","targets":[{"name":"tool-a","kind":["bin"]}]},
                {"name":"p2","targets":[{"name":"tool-b","kind":["bin"]}]}
            ]}"#,
        );
        let e = select_bin(&m, None, None).unwrap_err();
        assert!(
            e.contains("tool-a") && e.contains("tool-b"),
            "error must list candidates: {e}"
        );
        assert!(e.contains("--bin"), "error must hint at --bin: {e}");
    }

    #[test]
    fn package_selector_limits_candidates() {
        let s = select_bin(&meta(MULTI), Some("beta-tool"), Some("beta")).unwrap();
        assert_eq!(s.bin, "beta-tool");
        // bin exists but under a different package than selected
        let e = select_bin(&meta(MULTI), Some("beta-tool"), Some("alpha")).unwrap_err();
        assert!(
            e.contains("alpha:alpha"),
            "should list alpha candidates: {e}"
        );
    }

    #[test]
    fn package_selector_multiple_bins_without_match_errors() {
        // beta has only beta-tool (example target must not count as bin) via --package
        let s = select_bin(&meta(MULTI), None, Some("beta")).unwrap();
        assert_eq!(s.bin, "beta-tool");
        let m = meta(
            r#"{"packages":[{"name":"ws","targets":[
                {"name":"one","kind":["bin"]},
                {"name":"two","kind":["bin"]}
            ]}]}"#,
        );
        let e = select_bin(&m, None, Some("ws")).unwrap_err();
        assert!(e.contains("ws:one") && e.contains("ws:two"), "{e}");
    }

    #[test]
    fn unknown_bin_and_package_errors_list_candidates() {
        let e = select_bin(&meta(MULTI), Some("nope"), None).unwrap_err();
        assert!(e.contains("beta-tool"), "{e}");
        let e = select_bin(&meta(MULTI), None, Some("nope")).unwrap_err();
        assert!(e.contains("alpha") && e.contains("beta"), "{e}");
    }

    #[test]
    fn no_bins_errors() {
        let m = meta(
            r#"{"packages":[{"name":"libonly","targets":[{"name":"libonly","kind":["lib"]}]}]}"#,
        );
        assert!(select_bin(&m, None, None).is_err());
    }
}
