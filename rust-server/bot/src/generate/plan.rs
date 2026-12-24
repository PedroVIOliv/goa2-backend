//! Which games to generate: the plan of `gen1_selfplay_npz.py` (`_games`).
//!
//! Each game takes the heroes from the set (`pool`) and the format from `formats`, which repeats in a
//! cycle (`3v3,3v3,2v2`: two 3v3s for each 2v2). The training seeds start at
//! `TRAINING_SEEDS.0 + first_seed` and the validation ones at `VALIDATION_SEEDS.0 + first_seed`; the
//! format walks by the index in the whole list (training and then validation). The heroes come out of
//! `random.Random(f"{namespace}:{seed}").sample(pool, 2 * size)`, the first half is the red
//! team. The folder is `<out>/<train|validation>/<seed with 7 digits>-<n>v<n>`.

use crate::generate::GenerateError;
use goa2::py::PyRandom;
use std::path::{Path, PathBuf};

/// `TRAINING_SEEDS` and `VALIDATION_SEEDS` of `run_native_pool.py` (start inclusive, end exclusive).
pub const TRAINING_SEEDS: (u64, u64) = (0, 1_000_000);
pub const VALIDATION_SEEDS: (u64, u64) = (1_000_000, 1_010_000);

/// The hero set of production's default `--pool` (`d2b_start.sh`): the 32 official heroes.
pub const PRODUCTION_POOL: &str = "Arien,Bain,Brogan,Brynn,Cutter,Dodger,Emmitt,Garrus,Gydion,Hanu,Ignatia,Min,Misa,Mortimer,Mrak,NebKher,Razzle,Rowenna,Sabina,Silverarrow,Snorri,Swift,Takahide,Tali,Tigerclaw,Trinkets,Ursafar,Wasp,Whisper,Widget,Wuk,Xargatha";

/// What the seed is for.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    Training,
    Validation,
}

impl Purpose {
    /// O `split` do `meta.json`.
    pub fn split(self) -> &'static str {
        match self {
            Purpose::Training => "training",
            Purpose::Validation => "validation",
        }
    }

    /// The output's subfolder.
    pub fn folder(self) -> &'static str {
        match self {
            Purpose::Training => "train",
            Purpose::Validation => "validation",
        }
    }
}

/// What the plan needs to know (the script's arguments that count).
#[derive(Clone, Debug)]
pub struct PlanOptions {
    pub out: PathBuf,
    pub games: u64,
    pub validation_games: u64,
    pub first_seed: u64,
    /// Formats in a cycle: the size of each team (`3v3,3v3,2v2` is `[3, 3, 2]`).
    pub formats: Vec<usize>,
    pub pool: Vec<String>,
    pub namespace: String,
}

/// A game of the plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameSpec {
    pub seed: u64,
    pub purpose: Purpose,
    pub size: usize,
    pub red: Vec<String>,
    pub blue: Vec<String>,
    pub dir: PathBuf,
}

/// `"3v3,3v3,2v2"` into `[3, 3, 2]`. Only `NvN` is valid (equal teams, from 1 to 5).
pub fn parse_formats(text: &str) -> Result<Vec<usize>, GenerateError> {
    let bad =
        |item: &str| GenerateError::Option(format!("format {item:?}: use NvN, from 1v1 to 5v5"));
    let mut sizes = Vec::new();
    for item in text.split(',') {
        let item = item.trim();
        let (left, right) = item.split_once('v').ok_or_else(|| bad(item))?;
        let (a, b): (usize, usize) = (
            left.parse().map_err(|_| bad(item))?,
            right.parse().map_err(|_| bad(item))?,
        );
        if a != b || !(1..=5).contains(&a) {
            return Err(bad(item));
        }
        sizes.push(a);
    }
    Ok(sizes)
}

/// `"Arien,Bain"` into the names, with no empties; `"todos"` ("all") is the 32 of `PRODUCTION_POOL`.
pub fn parse_pool(text: &str) -> Vec<String> {
    let text = if text.trim() == "todos" {
        PRODUCTION_POOL
    } else {
        text
    };
    text.split(',')
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .map(str::to_string)
        .collect()
}

fn folder(out: &Path, purpose: Purpose, seed: u64, size: usize) -> PathBuf {
    out.join(purpose.folder())
        .join(format!("{seed:07}-{size}v{size}"))
}

/// The whole plan, in the script's order. Refuses what Python would refuse (or would fail at each
/// game): a set smaller than double the largest team, a seed outside the range of its end.
pub fn plan_games(opts: &PlanOptions) -> Result<Vec<GameSpec>, GenerateError> {
    if opts.formats.is_empty() {
        return Err(GenerateError::Option("--formats empty".into()));
    }
    if let Some(&biggest) = opts.formats.iter().max()
        && 2 * biggest > opts.pool.len()
    {
        return Err(GenerateError::Option(
            "the set needs at least twice the heroes of the largest team".into(),
        ));
    }
    let mut seen = std::collections::HashSet::new();
    if let Some(dup) = opts.pool.iter().find(|h| !seen.insert(h.as_str())) {
        return Err(GenerateError::Option(format!(
            "repeated hero in the set: {dup}"
        )));
    }
    let span = |purpose: Purpose, range: (u64, u64), count: u64| -> Result<(), GenerateError> {
        let Some(start) = range.0.checked_add(opts.first_seed) else {
            return Err(GenerateError::Option("--first-seed too large".into()));
        };
        if count > 0 && start.saturating_add(count) > range.1 {
            return Err(GenerateError::Option(format!(
                "the seeds of {} run from {start} to {} and the range ends at {}",
                purpose.split(),
                start.saturating_add(count) - 1,
                range.1 - 1
            )));
        }
        Ok(())
    };
    span(Purpose::Training, TRAINING_SEEDS, opts.games)?;
    span(Purpose::Validation, VALIDATION_SEEDS, opts.validation_games)?;

    let planned = (0..opts.games)
        .map(|i| (TRAINING_SEEDS.0 + opts.first_seed + i, Purpose::Training))
        .chain((0..opts.validation_games).map(|i| {
            (
                VALIDATION_SEEDS.0 + opts.first_seed + i,
                Purpose::Validation,
            )
        }));
    let mut games = Vec::new();
    for (index, (seed, purpose)) in planned.enumerate() {
        let size = opts.formats[index % opts.formats.len()];
        let mut random = PyRandom::from_text(&format!("{}:{seed}", opts.namespace));
        let heroes = random
            .sample(&opts.pool, 2 * size)
            .map_err(|e| GenerateError::Option(format!("hero draw: {e:?}")))?;
        games.push(GameSpec {
            seed,
            purpose,
            size,
            red: heroes[..size].to_vec(),
            blue: heroes[size..].to_vec(),
            dir: folder(&opts.out, purpose, seed, size),
        });
    }
    Ok(games)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> PlanOptions {
        PlanOptions {
            out: PathBuf::from("/out"),
            games: 4,
            validation_games: 1,
            first_seed: 5_000,
            formats: parse_formats("3v3,3v3,2v2").expect("formats"),
            pool: parse_pool(PRODUCTION_POOL),
            namespace: "gen1-npz-v1".into(),
        }
    }

    #[test]
    fn the_pool_names_are_split_and_todos_is_the_32_official_heroes() {
        assert_eq!(parse_pool(" Min, Wasp ,,"), ["Min", "Wasp"]);
        let all = parse_pool("todos");
        assert_eq!(all.len(), 32);
        assert_eq!(all.first().map(String::as_str), Some("Arien"));
    }

    #[test]
    fn formats_cycle_over_training_and_then_validation() {
        let games = plan_games(&options()).expect("plan");
        let sizes: Vec<usize> = games.iter().map(|g| g.size).collect();
        assert_eq!(sizes, [3, 3, 2, 3, 3]);
        assert_eq!(games[0].seed, 5_000);
        assert_eq!(games[4].seed, 1_005_000);
        assert_eq!(games[4].purpose, Purpose::Validation);
        assert_eq!(games[2].dir, PathBuf::from("/out/train/0005002-2v2"));
        assert_eq!(games[0].red.len(), 3);
        assert_eq!(games[2].blue.len(), 2);
    }

    #[test]
    fn a_seed_past_its_range_is_refused() {
        let mut o = options();
        o.first_seed = 999_998;
        assert!(plan_games(&o).is_err());
    }

    #[test]
    fn a_pool_too_small_is_refused() {
        let mut o = options();
        o.pool.truncate(5);
        assert!(plan_games(&o).is_err());
    }

    #[test]
    fn formats_must_be_equal_teams() {
        assert!(parse_formats("3v2").is_err());
        assert!(parse_formats("6v6").is_err());
        assert_eq!(parse_formats("1v1,2v2").expect("ok"), [1, 2]);
    }
}
