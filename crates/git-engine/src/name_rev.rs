use std::collections::HashMap;
use std::rc::Rc;

use git2::{Oid, Repository};
use shared_errors::Error;

use crate::describe::{DESCRIBE_OPERATION, TagRef, describe_error};
use crate::git_environment::optional_config;
use crate::history_topology::{CommitGraphFile, ReplaceMap, Topology};

const MERGE_WEIGHT: u64 = 65_535;
const DATE_SLOP_SECONDS: i64 = 86_400;
const HEADS: &str = "heads/";

#[derive(Clone)]
struct Name {
    base: Rc<str>,
    peeled: bool,
    date: i64,
    generation: u32,
    distance: u64,
    from_tag: bool,
}

impl Name {
    fn weight(&self) -> u64 {
        self.distance + if self.generation > 0 { MERGE_WEIGHT } else { 0 }
    }

    fn beats(&self, held: &Self) -> bool {
        if self.from_tag != held.from_tag {
            return self.from_tag;
        }
        let (new, old) = (self.weight(), held.weight());
        if self.from_tag {
            (self.date, new) < (held.date, old)
        } else {
            (new, self.date) < (old, held.date)
        }
    }

    fn shown(&self) -> String {
        match self.generation {
            0 if self.peeled => format!("{}^0", self.base),
            0 => self.base.to_string(),
            generation => format!("{}~{generation}", self.base),
        }
    }

    fn parent(&self, index: usize) -> Self {
        let mut name = self.clone();
        if index == 0 {
            name.generation += 1;
            name.distance += 1;
            return name;
        }
        let base = match self.generation {
            0 => format!("{}^{}", self.base, index + 1),
            generation => format!("{}~{generation}^{}", self.base, index + 1),
        };
        Self {
            base: base.into(),
            peeled: false,
            generation: 0,
            distance: self.distance + MERGE_WEIGHT,
            ..name
        }
    }
}

fn keep(names: &mut HashMap<Oid, Name>, oid: Oid, name: Name) -> bool {
    let better = names.get(&oid).is_none_or(|held| name.beats(held));
    if better {
        names.insert(oid, name);
    }
    better
}

pub(crate) fn containing_name(
    repo: &Repository,
    tips: &[&TagRef],
    target: Oid,
    all: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Option<String>, Error> {
    let graph = CommitGraphFile::open(repo)?;
    let replace = ReplaceMap::load(repo)?;
    let load = |oid| Topology::load(repo, graph.as_deref(), &replace, oid).map_err(describe_error);
    let cutoff = load(target)?.timestamp.saturating_sub(DATE_SLOP_SECONDS);
    let mut starts = Vec::with_capacity(tips.len());
    for tip in tips {
        checkpoint()?;
        if load(tip.commit)?.timestamp >= cutoff {
            starts.push(*tip);
        }
    }
    starts.sort_by_key(|tip| (!tip.is_tag, tip.date));
    let mut names = HashMap::new();
    for tip in starts {
        let base = match (all, tip.path.strip_prefix(HEADS)) {
            (false, _) => {
                let short = String::from_utf8_lossy(&tip.short).into_owned();
                let shadow = repo.find_reference(&format!("refs/{short}"));
                match optional_config(shadow, DESCRIBE_OPERATION)? {
                    Some(_) => tip.path.clone(),
                    None => short,
                }
            }
            (true, Some(branch)) => branch.to_owned(),
            (true, None) => tip.path.clone(),
        };
        let name = Name {
            base: base.into(),
            peeled: tip.annotated,
            date: tip.date,
            generation: 0,
            distance: 0,
            from_tag: tip.is_tag,
        };
        if !keep(&mut names, tip.commit, name) {
            continue;
        }
        let mut pending = vec![tip.commit];
        while let Some(current) = pending.pop() {
            checkpoint()?;
            let Some(held) = names.get(&current).cloned() else { continue };
            for (index, parent) in load(current)?.parents.into_iter().enumerate().rev() {
                if load(parent)?.timestamp >= cutoff && keep(&mut names, parent, held.parent(index))
                {
                    pending.push(parent);
                }
            }
        }
    }
    Ok(names.get(&target).map(Name::shown))
}
