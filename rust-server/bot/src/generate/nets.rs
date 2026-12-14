//! The networks of a league (`league --net NAME=FILE`, an entrant's `+NAME`): each file loaded once
//! and shared by `Arc`, and the check that every network takes the league's schemas.
//!
//! **Memory.** A network is its weights (3.4 MB for `h3-b`) and nothing else: the scratch of the
//! evaluation belongs to each game's `NetValue`. Two networks in a league cost two weight sets, however
//! many threads and games share them.

use crate::generate::GenerateError;
use crate::net::Net;
use crate::tensor::decision::Translator;
use crate::tensor::schema::Schemas;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// An entrant's network: the `NAME` of `brawler@9+NAME` and, once `Entrant::using` looked it up,
/// the network. Entrants that name the same network share one `Arc`.
#[derive(Clone)]
pub struct NetRef {
    pub name: String,
    net: Option<Arc<Net>>,
}

impl NetRef {
    /// A network known by name only: it still has to be found (`Entrant::using`).
    pub(crate) fn named(name: &str) -> NetRef {
        NetRef {
            name: name.to_string(),
            net: None,
        }
    }

    pub(crate) fn found(&self, net: &Arc<Net>) -> NetRef {
        NetRef {
            name: self.name.clone(),
            net: Some(Arc::clone(net)),
        }
    }

    /// The network, once `Entrant::using` found it.
    pub fn net(&self) -> Option<&Arc<Net>> {
        self.net.as_ref()
    }
}

impl fmt::Debug for NetRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "NetRef({}{})",
            self.name,
            if self.net.is_some() {
                ""
            } else {
                ", not found"
            }
        )
    }
}

impl PartialEq for NetRef {
    fn eq(&self, other: &NetRef) -> bool {
        self.name == other.name
            && match (&self.net, &other.net) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            }
    }
}

/// Whether `text` can name a network: letters, digits, `_` and `-`, at least one. Anything else
/// after a `+` is not a network suffix (a style file's name may have a `+`).
pub fn is_net_name(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Takes the `+NAME` that ends an entrant's text (a league's entrant, a `live_league` side) off it: what
/// follows the last `+` is a network only if it is a name, so a `+` of a file name stays where it is.
pub fn split_net_suffix(text: &str) -> (&str, Option<&str>) {
    match text.rsplit_once('+') {
        Some((before, name)) if is_net_name(name) => (before, Some(name)),
        _ => (text, None),
    }
}

/// `--net NAME=FILE`.
pub fn parse_net_option(value: &str) -> Result<(String, PathBuf), GenerateError> {
    let bad = || {
        GenerateError::Option(format!(
            "--net: {value:?} is not NAME=FILE (the name: letters, digits, _ and -)"
        ))
    };
    let (name, file) = value.split_once('=').ok_or_else(bad)?;
    if !is_net_name(name) || file.is_empty() {
        return Err(bad());
    }
    Ok((name.to_string(), file.into()))
}

/// Loads each file once (the same file named twice is one `Arc`) and checks that it takes `schemas`:
/// the digests it was trained with. The networks come back in the order of `paths`.
pub fn load_all(paths: &[&Path], schemas: &Schemas) -> Result<Vec<Arc<Net>>, GenerateError> {
    let translator = Translator::new(schemas)?;
    let mut loaded: Vec<(PathBuf, Arc<Net>)> = Vec::with_capacity(paths.len());
    let mut nets = Vec::with_capacity(paths.len());
    for &path in paths {
        // A file that cannot be resolved falls through to `Net::load`, which says why.
        let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some((_, net)) = loaded.iter().find(|(k, _)| *k == key) {
            nets.push(Arc::clone(net));
            continue;
        }
        let net = Net::load(path)
            .map_err(|e| GenerateError::Setup(format!("{}: {e}", path.display())))?;
        if net.schema_digests() != translator.schema_digests() {
            let short = |d: &str| d.chars().take(12).collect::<String>();
            let (have, want) = (net.schema_digests(), translator.schema_digests());
            return Err(GenerateError::Option(format!(
                "{}: the network was trained with other tensor schemas than the ones loaded \
                 (--schemas): decision {} and value {} against {} and {}",
                path.display(),
                short(have.0),
                short(have.1),
                short(want.0),
                short(want.1)
            )));
        }
        let net = Arc::new(net);
        loaded.push((key, Arc::clone(&net)));
        nets.push(net);
    }
    Ok(nets)
}
