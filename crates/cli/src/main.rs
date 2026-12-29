//! macime command line: try the engine, benchmark it, check scheme detection.
//!   cli try [scheme]                  type interactively (optional shuangpin: flypy, mspy, ...)
//!   cli keys <letters...>             scripted typing: _ space, < backspace, ^ enter, + right
//!   cli bench <schema> <sent|word> <quan|flypy|jian>
//!   cli flow <schema> <quan|jian>     word-by-word typing with commits
//!   cli dump <schema> <kind> <scheme> <k> <out.tsv>   candidates for reranking experiments
//!   cli detect                        detection accuracy on the benchmark sentences
//!   cli predict <system> <rows.tsv> <column> <out> <shard> <shards>   candidates for the paper's test set
use crossterm::{
    cursor, event,
    event::{Event, KeyCode, KeyEventKind, KeyModifiers},
    execute, terminal,
};
use engine::{detect::Detector, rime::Rime, Engine, Habit, Key, Paths, Reader, QUANPIN};
use std::io::{stdout, Write};
use std::path::PathBuf;
use std::time::Instant;

fn root() -> PathBuf {
    std::env::var_os("MACIME_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().map(strip).unwrap())
}

/// canonicalize() yields \\?\ paths, which librime does not accept.
fn strip(p: PathBuf) -> PathBuf {
    PathBuf::from(p.to_string_lossy().trim_start_matches(r"\\?\"))
}

/// Benchmarks use a throwaway user directory so they never touch learned words.
fn scratch(name: &str) -> Paths {
    let mut p = Paths::project(&root());
    p.user = root().join("data/bench/user").join(name);
    std::fs::create_dir_all(&p.user).unwrap();
    p
}

fn rows(kind: &str) -> Vec<Vec<String>> {
    // MACIME_BENCH: another folder, for test sets that must not stay with the project.
    let dir = std::env::var_os("MACIME_BENCH").map_or(root().join("data/bench"), PathBuf::from);
    let f = dir.join(format!("{kind}.tsv"));
    std::fs::read_to_string(&f)
        .unwrap_or_else(|e| panic!("{}: {e}", f.display()))
        .lines()
        .map(|l| l.split('\t').map(str::to_string).collect())
        .collect()
}

/// Which test column holds the letters for a typing style.
fn column(scheme: &str) -> usize {
    match scheme {
        "quan" => 2,
        "flypy" => 3,
        "jian" => 4,
        _ => panic!("scheme must be quan, flypy or jian"),
    }
}

fn bench(schema: &str, kind: &str, scheme: &str) -> Result<(), String> {
    let p = scratch(&format!("{schema}-{kind}-{scheme}"));
    let rime = Rime::load(&p.dll, &p.shared, &p.user, &p.build)?;
    let s = rime.session(schema)?;
    let col = column(scheme);
    let (mut n, mut top1, mut top3, mut top9, mut chars, mut chars_ok) = (0, 0, 0, 0, 0, 0);
    let (mut worst, mut spent) = (0.0f64, 0.0f64);
    let mut misses = vec![];
    for r in rows(kind) {
        rime.clear(s);
        for c in r[col].bytes() {
            let t = Instant::now();
            rime.key(s, c as i32);
            rime.candidates(s, 9);
            let ms = t.elapsed().as_secs_f64() * 1e3;
            worst = worst.max(ms);
            spent += ms;
        }
        let list = rime.candidates(s, 9);
        let target = &r[1];
        n += 1;
        let at = list.iter().position(|c| c == target);
        top1 += (at == Some(0)) as u32;
        top3 += at.is_some_and(|i| i < 3) as u32;
        top9 += at.is_some() as u32;
        if let Some(first) = list.first() {
            chars += target.chars().count();
            chars_ok += target.chars().zip(first.chars()).filter(|(a, b)| a == b).count();
            if at != Some(0) && misses.len() < 8 {
                misses.push(format!("{target}->{first}"));
            }
        }
    }
    let keys: usize = rows(kind).iter().map(|r| r[col].len()).sum();
    let pc = |x: u32| 100.0 * x as f64 / n as f64;
    println!(
        "{schema} {kind} {scheme} n={n} top1={:.1}% top3={:.1}% page1={:.1}% char1={:.1}% avg={:.2}ms worst={worst:.1}ms\n   misses: {}",
        pc(top1), pc(top3), pc(top9), 100.0 * chars_ok as f64 / chars as f64, spent / keys as f64, misses.join("  ")
    );
    rime.destroy(s);
    Ok(())
}

/// Realistic typing: word by word, committing each one, so earlier words are context.
fn flow(schema: &str, scheme: &str) -> Result<(), String> {
    let col = column(scheme);
    let p = scratch(&format!("{schema}-flow-{scheme}"));
    let rime = Rime::load(&p.dll, &p.shared, &p.user, &p.build)?;
    let mut s = rime.session(schema)?;
    let (mut n, mut top1, mut top3, mut top9) = (0, 0, 0, 0);
    let mut misses = vec![];
    for r in rows("word") {
        if r[0].is_empty() {
            rime.destroy(s);
            s = rime.session(schema)?;
        }
        for c in r[col].bytes() {
            rime.key(s, c as i32);
        }
        let at = rime.candidates(s, 60).iter().position(|c| *c == r[1]);
        n += 1;
        top1 += (at == Some(0)) as u32;
        top3 += at.is_some_and(|i| i < 3) as u32;
        top9 += at.is_some_and(|i| i < 9) as u32;
        if at != Some(0) && misses.len() < 12 {
            misses.push(format!("{}[{}]->{}", r[0], r[1], rime.candidates(s, 1).join("")));
        }
        match at {
            Some(i) => {
                rime.select(s, i);
                rime.take_commit(s);
            }
            None => rime.clear(s),
        }
        rime.clear(s);
    }
    let pc = |x: u32| 100.0 * x as f64 / n as f64;
    println!("{schema} flow {scheme} n={n} top1={:.1}% top3={:.1}% page1={:.1}%\n   misses: {}", pc(top1), pc(top3), pc(top9), misses.join("  "));
    rime.destroy(s);
    Ok(())
}

/// Write the top k candidates for every test row, for offline reranking experiments.
/// Columns: context, target, letters, candidates...
fn dump(schema: &str, kind: &str, scheme: &str, k: usize, out: &str) -> Result<(), String> {
    let col = column(scheme);
    let p = scratch(&format!("{schema}-dump-{scheme}"));
    let rime = Rime::load(&p.dll, &p.shared, &p.user, &p.build)?;
    let mut s = rime.session(schema)?;
    let mut text = String::new();
    for r in rows(kind) {
        if r[0].is_empty() {
            rime.destroy(s);
            s = rime.session(schema)?;
        }
        rime.clear(s);
        for c in r[col].bytes() {
            rime.key(s, c as i32);
        }
        let list = rime.candidates(s, k);
        text += &format!("{}\t{}\t{}\t{}\n", r[0], r[1], r[col], list.join("\t"));
        // Commit what the user meant, as they would, so the engine sees the same history.
        match list.iter().position(|c| *c == r[1]) {
            Some(i) => {
                rime.select(s, i);
                rime.take_commit(s);
            }
            None => rime.clear(s),
        }
        rime.clear(s);
    }
    rime.destroy(s);
    std::fs::write(out, text).map_err(|e| e.to_string())
}

/// Scores of the model for candidates after some text, to check against tools/evil.py, and how
/// long they take.
fn lmscore(ctx: &str, cands: &[&str]) -> Result<(), String> {
    let t = Instant::now();
    let m = engine::llama::Llama::load(&Paths::project(&root()).lm)?;
    println!("loaded in {:?}", t.elapsed());
    let t = Instant::now();
    let mut s = m.start();
    m.feed(&mut s, ctx);
    println!("read {} characters in {:?}", ctx.chars().count(), t.elapsed());
    for _ in 0..3 {
        let t = Instant::now();
        let lp = m.score(&s, cands);
        let took = t.elapsed();
        let list: Vec<String> = cands.iter().zip(&lp).map(|(c, l)| format!("{c}={l:.4}")).collect();
        println!("{} in {took:?}", list.join(" "));
    }
    Ok(())
}

/// For the paper: the first ten candidates of one system for every row of a test set, so that all
/// scores are computed in one place (tools/paper/score.py) and systems can be compared row by row.
/// Rows: id, text before, the last words of it as "text|letters ...", target, then one column per way
/// of typing with the letters of each character set apart ("jin t w s"). Lines out: id, candidates.
///   rime, rime+gram   librime with the rime-ice dictionary, without and with the Wanxiang grammar
///   rerank            rime+gram, its list reordered by Evil-1
///   full              the engine; a second file, .decoder, has its decoder's own order
///   lm, lm-given      Evil-1 alone (beam.rs), on the letters as typed and cut into syllables
fn predict(system: &str, file: &str, column: usize, out: &str, shard: usize, shards: usize) -> Result<(), String> {
    const KEEP: usize = 10;
    let raw = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
    let rows: Vec<Vec<&str>> = raw.lines().skip(1).map(|l| l.split('\t').collect()).enumerate().filter(|(i, _)| i % shards == shard).map(|(_, r)| r).collect();
    // The same as the engine keeps: the end of what is there. MACIME_NOCTX=1: nobody sees any of it.
    let alone = std::env::var("MACIME_NOCTX").is_ok_and(|v| v == "1");
    let context = |r: &[&str]| -> String { if alone { String::new() } else { r[1].chars().skip(r[1].chars().count().saturating_sub(32)).collect() } };
    let (mut lines, mut decoder, mut ends, mut seps) = (String::new(), String::new(), String::new(), String::new());
    if system.starts_with("lm") {
        let p = Paths::project(&root());
        let lm = engine::llama::Llama::load(&p.lm)?;
        let chars = engine::beam::Chars::load(&p.shared.join("cn_dicts/8105.dict.yaml"))?;
        // MACIME_BEAM: 16 is PinyinGPT's. MACIME_CUT: what a bare initial costs, tuned on the dev set.
        let (width, cut) = (number("MACIME_BEAM", 16.0) as usize, number("MACIME_CUT", 2.0));
        let mut took = vec![];
        for r in &rows {
            let mut state = lm.start();
            lm.feed(&mut state, &context(r));
            let typed = r[column].replace(' ', "");
            let tokens: Vec<&str> = if system == "lm-given" { r[column].split(' ').collect() } else { vec![&typed] };
            lines += &format!("{}\t{}\n", r[0], engine::beam::search(&lm, &chars, &state, &tokens, width, cut, KEEP, &mut took).join("\t"));
        }
        took.sort_by(|a, b| a.total_cmp(b));
        let at = |p: f64| took[((took.len() - 1) as f64 * p) as usize];
        if !took.is_empty() {
            eprintln!("{system}: {} letters, median {:.1} ms, 90% {:.1}, 99% {:.1}", took.len(), at(0.5), at(0.9), at(0.99));
        }
    } else {
        let tag = format!("predict-{}-{}-{shard}", system.replace('+', "-"), std::env::var("MACIME_TAG").unwrap_or_default());
        let mut e = Engine::new_with(&scratch(&tag), None, "mi_bench_ms")?;
        experiment(&mut e)?;
        let feats = std::env::var("MACIME_FEATS").is_ok();
        match system {
            "rime" => (e.gram_on, _) = (false, e.set_lm(false)),
            "rime+gram" => e.set_lm(false),
            "rerank" => (e.pool_on, e.split_on) = (false, false),
            "full" => {}
            _ => return Err(format!("no system {system}")),
        }
        for r in &rows {
            // rime sees earlier words only when they were typed in the same session.
            e.restart_sessions()?;
            e.set_habit(Habit::default());
            for w in r[2].split(' ').filter(|w| !w.is_empty() && !alone) {
                let (text, letters) = w.split_once('|').ok_or("word without letters")?;
                e.set_context("");
                type_letters(&mut e, letters);
                e.commit_text(text);
            }
            e.set_context(&context(r));
            type_letters(&mut e, &r[column].replace(' ', ""));
            let list: Vec<String> = e.list_texts().into_iter().take(KEEP).collect();
            lines += &format!("{}\t{}\n", r[0], list.join("\t"));
            if feats {
                // What there was to choose from: text|lm|gram|dict|place in rime's, the decoder's, the model's list.
                let o = |v: Option<usize>| v.map_or(-1, |i| i as i64);
                let items = e.last_pool.iter().map(|(t, x)| format!("{t}|{}|{}|{}|{}|{}|{}", x.lm, x.gram, x.dict, o(x.rime), o(x.dec), o(x.beam)));
                decoder += &format!("{}\t{}\t{}\n", r[0], e.abbreviated() as u8, items.collect::<Vec<_>>().join("\t"));
                // In the same order, for tune.py --extra.
                for (to, which) in [(&mut ends, 0), (&mut seps, 1)] {
                    let v = e.last_pool.iter().map(|(_, x)| [x.end, x.sep][which].to_string());
                    *to += &format!("{}\t{}\n", r[0], v.collect::<Vec<_>>().join("\t"));
                }
            } else if system == "full" {
                let mut own: Vec<(usize, &String)> = e.last_pool.iter().filter_map(|(t, f)| Some((f.dec?, t))).collect();
                own.sort();
                let own: Vec<&str> = own.iter().take(KEEP).map(|x| x.1.as_str()).collect();
                decoder += &format!("{}\t{}\n", r[0], own.join("\t"));
            }
            e.reset();
        }
        if system == "full" {
            std::fs::write(format!("{out}.decoder"), decoder).map_err(|e| e.to_string())?;
        }
        if feats {
            std::fs::write(format!("{out}.end"), ends).map_err(|e| e.to_string())?;
            std::fs::write(format!("{out}.sep"), seps).map_err(|e| e.to_string())?;
        }
    }
    std::fs::write(out, lines).map_err(|e| e.to_string())
}

/// Letters into the composition; candidates are looked for only after the last one.
fn type_letters(e: &mut Engine, letters: &str) {
    e.reset();
    let last = letters.len().max(1) - 1;
    for (i, c) in letters.chars().enumerate() {
        e.quiet = i < last;
        e.key(Key::Char(c));
    }
}

/// The size of the sentence decoder, for experiments.
fn decoder_size(e: &mut Engine) -> Result<(), String> {
    // MACIME_DECODE=<words per stretch>,<beam>[,<sentences>]: decoder size, for experiments.
    if let Some((k, b)) = std::env::var("MACIME_DECODE").ok().and_then(|v| v.split_once(',').map(|(a, b)| (a.to_string(), b.to_string()))) {
        e.span_keep = k.parse().map_err(|_| "MACIME_DECODE")?;
        let (b, keep) = b.split_once(',').unwrap_or((b.as_str(), ""));
        e.beam = b.parse().map_err(|_| "MACIME_DECODE")?;
        if !keep.is_empty() {
            e.dec_keep = keep.parse().map_err(|_| "MACIME_DECODE")?;
        }
    }
    Ok(())
}

/// Typing through the whole engine with the character model, as a user would: the text before
/// each word is the context. Model scores are taken once per row and every weight is tried on
/// them; `half` (even|odd|all sentences) keeps tuning and reporting apart.
fn eflow(kind: &str, scheme: &str, half: &str, schema: &str, max: usize) -> Result<(), String> {
    const WEIGHTS: [f32; 12] = [0.0, 0.25, 0.5, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 1e9];
    // page1 below counts the first nine after reordering, so a longer reordered group can raise it.
    let col = column(scheme);
    // MACIME_TAG keeps the user folders of runs going at the same time apart.
    let tag = std::env::var("MACIME_TAG").unwrap_or_default();
    let mut e = Engine::new_with(&scratch(&format!("eflow-{kind}-{scheme}-{half}-{schema}-{max}{tag}")), None, schema)?;
    e.rerank_max = max;
    // MACIME_LIMIT: stop after this many rows, to compare with slower experiments on the same rows.
    let limit: usize = std::env::var("MACIME_LIMIT").ok().and_then(|v| v.parse().ok()).unwrap_or(usize::MAX);
    // MACIME_SHARD=<i>/<n>: only the i-th of every n sentences (of the half), to run parts side by side.
    let (shard, shards) = std::env::var("MACIME_SHARD")
        .ok()
        .and_then(|v| v.split_once('/').and_then(|(a, b)| Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?))))
        .unwrap_or((0, 1));
    if !e.has_lm() {
        return Err("no data/lm/evil-1.q8_0.gguf".into());
    }
    e.set_habit(Habit::default());
    // MACIME_ENGINE=1: also count the engine's own final order (model on, sentence decoder in).
    let engine = std::env::var("MACIME_ENGINE").is_ok_and(|v| v == "1");
    e.set_lm(engine);
    // MACIME_POOL=off: no sentence decoder. MACIME_FEATS=<file>: write what it chose from.
    match std::env::var("MACIME_POOL").ok().as_deref() {
        Some("off") => e.pool_on = false,
        Some("full") => e.pool_full = true,
        Some("initials") => e.pool_full = false,
        _ => {}
    }
    // MACIME_SPLIT=off: no words from other splits of short input.
    match std::env::var("MACIME_SPLIT").ok().as_deref() {
        Some("off") => e.split_on = false,
        Some("decode") => e.split_decode = true,
        _ => {}
    }
    // MACIME_SPAN_CHAR=<n>: characters the decoder keeps for a single spelled syllable.
    if let Some(n) = std::env::var("MACIME_SPAN_CHAR").ok().and_then(|v| v.parse().ok()) {
        e.span_keep_char = n;
    }
    // MACIME_POOL_MIN=<characters>: shortest first candidate the decoder runs for.
    if let Some(n) = std::env::var("MACIME_POOL_MIN").ok().and_then(|v| v.parse().ok()) {
        e.pool_min_chars = n;
    }
    // MACIME_SEARCH=<dict>,<gram>,<per word>: how the decoder's search scores words.
    if let Ok(v) = std::env::var("MACIME_SEARCH") {
        let p: Vec<f64> = v.split(',').map(|x| x.parse().map_err(|_| "MACIME_SEARCH")).collect::<Result<_, _>>()?;
        e.search = engine::decode::Search { dict: p[0], gram: p[1], per_word: p[2] };
    }
    decoder_size(&mut e)?;
    experiment(&mut e)?;
    let mut feats_out = std::env::var("MACIME_FEATS").ok().map(|p| std::fs::File::create(p).map_err(|e| e.to_string())).transpose()?;
    let mut eng_hits = [0usize; 3];
    // MACIME_COMMIT=1: commit each target through the engine, so rime also sees the words before
    // (the grammar schema guesses from them); fresh sessions at every new sentence.
    let commit = std::env::var("MACIME_COMMIT").is_ok_and(|v| v == "1");
    // MACIME_GRAM: off, or the most syllables of abbreviated input that the grammar session takes.
    match std::env::var("MACIME_GRAM").ok().as_deref() {
        Some("off") => e.gram_on = false,
        Some(v) => e.gram_abbrev_max = v.parse().map_err(|_| "MACIME_GRAM: off or a number")?,
        None => {}
    }
    let (mut n, mut sentence) = (0usize, 0usize);
    let mut hits = [[0usize; 3]; WEIGHTS.len()];
    let mut fixed = vec![];
    let mut broke = vec![];
    let t = Instant::now();
    for r in rows(kind) {
        if r[0].is_empty() {
            sentence += 1;
        }
        if (half == "even" && sentence % 2 == 1) || (half == "odd" && sentence % 2 == 0) {
            continue;
        }
        if (sentence / 2) % shards != shard {
            continue;
        }
        if n >= limit {
            break;
        }
        if commit && r[0].is_empty() {
            e.restart_sessions()?;
        }
        e.set_habit(Habit::default());
        e.reset();
        e.set_context(&r[0]);
        // The order after the last letter does not depend on those before it: rank only once.
        let last = r[col].chars().count() - 1;
        for (i, c) in r[col].chars().enumerate() {
            e.quiet = i < last;
            e.key(Key::Char(c));
        }
        if engine {
            let shown = e.list_texts();
            if let Some(at) = shown.iter().position(|t| *t == r[1]) {
                eng_hits[0] += (at == 0) as usize;
                eng_hits[1] += (at < 3) as usize;
                eng_hits[2] += (at < 9) as usize;
            }
            if let Some(f) = feats_out.as_mut() {
                use std::io::Write;
                let items: Vec<String> = e
                    .last_pool
                    .iter()
                    .map(|(t, x)| {
                        let o = |v: Option<usize>| v.map_or(-1, |i| i as i64);
                        format!("{t}|{}|{}|{}|{}|{}", x.lm, x.gram, x.dict, o(x.rime), o(x.dec))
                    })
                    .collect();
                writeln!(f, "{}\t{}\t{}\t{}", sentence % 2, r[1], e.abbreviated() as u8, items.join("\t")).map_err(|e| e.to_string())?;
            }
        }
        let (list, lp) = if engine { (vec![], vec![]) } else { e.candidates_scored() };
        n += 1;
        for (wi, &w) in WEIGHTS.iter().enumerate() {
            let mut order: Vec<usize> = (0..list.len()).collect();
            let key = |i: usize| lp[i] - w * ((i + 1) as f32).ln();
            order[..lp.len()].sort_by(|&a, &b| key(b).total_cmp(&key(a)));
            if let Some(at) = order.iter().position(|&i| list[i] == r[1]) {
                hits[wi][0] += (at == 0) as usize;
                hits[wi][1] += (at < 3) as usize;
                hits[wi][2] += (at < 9) as usize;
            }
            if wi == 5 && !lp.is_empty() {
                let (was, now) = (list[0] == r[1], list[order[0]] == r[1]);
                let note = format!("{}[{}]: {}->{}", r[0].chars().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect::<String>(), r[col], list[0], list[order[0]]);
                if !was && now && fixed.len() < 10 {
                    fixed.push(note);
                } else if was && !now && broke.len() < 10 {
                    broke.push(note);
                }
            }
        }
        if commit {
            e.commit_text(&r[1]);
        }
        e.reset();
    }
    println!("eflow {kind} {scheme} {half} {schema} max={max}: n={n} in {:.0}s", t.elapsed().as_secs_f64());
    if engine {
        let pc = |x: usize| 100.0 * x as f64 / n as f64;
        println!("  engine order: top1 {:.1}%  top3 {:.1}%  page1 {:.1}%", pc(eng_hits[0]), pc(eng_hits[1]), pc(eng_hits[2]));
        // For adding up shards.
        println!("counts\t{kind}\t{scheme}\t{half}\t{n}\t{}\t{}\t{}", eng_hits[0], eng_hits[1], eng_hits[2]);
        return Ok(());
    }
    for (wi, w) in WEIGHTS.iter().enumerate() {
        let pc = |x: usize| 100.0 * x as f64 / n as f64;
        let label = if *w > 1e8 { "off".to_string() } else { format!("{w}") };
        println!("  weight {label:>5}: top1 {:.1}%  top3 {:.1}%  page1 {:.1}%", pc(hits[wi][0]), pc(hits[wi][1]), pc(hits[wi][2]));
    }
    println!("  fixed at 2.0: {}\n  broken at 2.0: {}", fixed.join("  "), broke.join("  "));
    Ok(())
}

/// The user's own choices once more, in order and from nothing learned: how often would each have
/// been first? Prints counts only. Reads the file; what is learned meanwhile goes to a scratch folder.
/// MACIME_OWN, MACIME_PICK, MACIME_LAST: other values for the engine's own_weight, pick_char and pick_last.
fn replay(file: &str) -> Result<(), String> {
    let set = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<f32>().ok());
    let p = scratch(&format!("replay{}", std::env::var("MACIME_TAG").unwrap_or_default()));
    // Our own scratch copy of an earlier run.
    let _ = std::fs::remove_file(p.user.join("picks.txt"));
    let _ = std::fs::remove_dir_all(p.user.join("macime.userdb"));
    let mut e = Engine::new(&p, None)?;
    if let Some(x) = set("MACIME_OWN") {
        e.own_weight = x;
    }
    if let Some(x) = set("MACIME_PICK") {
        e.pick_char = x;
    }
    if let Some(x) = set("MACIME_LAST") {
        e.pick_last = x;
    }
    let raw = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    let (mut n, mut hits) = (0, [0; 3]);
    let mut one = (0, 0);
    for l in raw.lines() {
        // A third column: other letters to test the word with, before it is chosen for the first ones.
        let f: Vec<&str> = l.split('\t').collect();
        let [letters, text, ref test @ ..] = f[..] else { continue };
        let test = test.first().copied().unwrap_or(letters);
        for typed in [test, letters] {
            e.reset();
            let last = typed.chars().count().max(1) - 1;
            for (i, c) in typed.chars().enumerate() {
                e.quiet = i < last;
                e.key(Key::Char(c));
            }
            if typed == test && !test.is_empty() {
                let at = e.list_texts().iter().position(|t| t == text);
                n += 1;
                if text.chars().count() == 1 {
                    one = (one.0 + 1, one.1 + (at == Some(0)) as usize);
                    if at != Some(0) && std::env::var_os("MACIME_SHOW").is_some() {
                        let first: String = e.list_texts().into_iter().take(3).collect::<Vec<_>>().join("");
                        println!("{typed} {text} at {at:?}, first {first}, after {}", e.history());
                    }
                }
                for (h, k) in hits.iter_mut().zip([1, 3, 9]) {
                    *h += at.is_some_and(|i| i < k) as usize;
                }
                if test == letters {
                    break;
                }
            }
        }
        let out = e.commit_text(text);
        e.remember(if out.is_empty() { text } else { &out });
    }
    let pc = |x: usize| 100.0 * x as f64 / n as f64;
    println!(
        "replay own {} pick {} last {}: n={n} top1 {:.1}% top3 {:.1}% page1 {:.1}%; single characters {} of {}",
        e.own_weight,
        e.pick_char,
        e.pick_last,
        pc(hits[0]),
        pc(hits[1]),
        pc(hits[2]),
        one.1,
        one.0
    );
    Ok(())
}

/// For each test row, the words the dictionary offers for every stretch of letters: input for
/// the sentence decoder experiment. Lines: "R ctx target letters", then "S i j word...".
fn spans(kind: &str, scheme: &str, out: &str, shard: usize, shards: usize) -> Result<(), String> {
    const LONGEST: usize = 12;
    const KEEP: usize = 6;
    let col = column(scheme);
    let p = scratch(&format!("spans-{kind}-{scheme}-{shard}"));
    let rime = Rime::load(&p.dll, &p.shared, &p.user, &p.build)?;
    let s = rime.session("mi_bench_base")?;
    let mut text = String::new();
    for (n, r) in rows(kind).into_iter().enumerate() {
        if n % shards != shard {
            continue;
        }
        let letters = r[col].as_bytes();
        text += &format!("R\t{n}\t{}\t{}\t{}\n", r[0], r[1], r[col]);
        for i in 0..letters.len() {
            // Grow the stretch one letter at a time instead of retyping it.
            rime.clear(s);
            for j in i + 1..=letters.len().min(i + LONGEST) {
                rime.key(s, letters[j - 1] as i32);
                // A candidate reads every letter when it has one character per syllable shown.
                let syllables = rime.preedit(s).0.split([' ', '\'']).filter(|x| !x.is_empty()).count();
                let words: Vec<String> = rime
                    .candidates(s, 12)
                    .into_iter()
                    .filter(|w| w.chars().count() == syllables && w.chars().all(|c| !c.is_ascii()))
                    .take(KEEP)
                    .collect();
                if !words.is_empty() {
                    text += &format!("S\t{i}\t{j}\t{}\n", words.join("\t"));
                }
            }
        }
    }
    rime.destroy(s);
    std::fs::write(out, text).map_err(|e| e.to_string())
}

/// Accuracy on the user's own typing, from user/stats.txt (counts only, no text).
fn stats() -> Result<(), String> {
    use engine::stats::{Stats, LETTERS};
    let p = Paths::project(&root());
    let s = Stats::load(&p.user.join("stats.txt"));
    let names = [("zh", "中文（一次选完）"), ("part", "中文（分几次选）"), ("en", "英文"), ("mix", "中英混合")];
    let mut all = [0u64; 11];
    for (kind, name) in names {
        println!("{name}");
        for letters in LETTERS {
            let mut by = [0u64; 11];
            for ((k, l, pos), n) in s.counts() {
                if k == kind && l == letters {
                    by[*pos as usize] += n;
                    all[*pos as usize] += n;
                }
            }
            let total: u64 = by.iter().sum();
            if total > 0 {
                let pc = |a: u64| 100.0 * a as f64 / total as f64;
                println!(
                    "  {letters:>4} 个字母: {total:>6} 次  第一个 {:.1}%  前三 {:.1}%  第一页 {:.1}%",
                    pc(by[1]),
                    pc(by[1..=3].iter().sum()),
                    pc(by[1..=9].iter().sum())
                );
            }
        }
    }
    let total: u64 = all.iter().sum();
    if total == 0 {
        println!("还没有记录。");
    } else {
        let pc = |a: u64| 100.0 * a as f64 / total as f64;
        println!("合计 {total} 次：第一个 {:.1}%  前三 {:.1}%  第一页 {:.1}%", pc(all[1]), pc(all[1..=3].iter().sum()), pc(all[1..=9].iter().sum()));
    }
    Ok(())
}

fn detect() -> Result<(), String> {
    let d = Detector::load(&Paths::project(&root()).shared.join("syllable_model.txt"))?;
    for kind in ["word", "sent"] {
        for (label, prior) in [("neutral", 0.0), ("after habit", 6.0), ("against habit", -2.0)] {
            let mut line = format!("{kind:5} {label:13}");
            for (col, sign, name) in [(2, 1.0, "quanpin"), (3, -1.0, "flypy")] {
                let (mut ok, mut n) = (0, 0);
                let mut bad = vec![];
                // Spelled identically in both schemes (de, wo, ni): either answer is right.
                for r in rows(kind).into_iter().filter(|r| r[2] != r[3]) {
                    n += 1;
                    if (d.log_odds(QUANPIN, "mi_sp_flypy", &r[col]) + prior * sign) * sign >= 0.0 {
                        ok += 1;
                    } else if bad.len() < 6 {
                        bad.push(format!("{}={}", r[col], r[1]));
                    }
                }
                line += &format!("  {name}: {:.2}% of {n} [wrong: {}]", 100.0 * ok as f64 / n as f64, bad.join(" "));
            }
            println!("{line}");
        }
    }
    Ok(())
}

/// Does adding English steal Chinese input, and is English itself recognised?
fn english(abbrev: f64) -> Result<(), String> {
    let shared = Paths::project(&root()).shared;
    let mut r = Reader::load(&shared, None)?;
    r.detector = Detector::load_with(&shared.join("syllable_model.txt"), abbrev)?;
    println!("== abbreviation weight {abbrev}");
    for (name, col) in [("full pinyin", 2), ("abbreviated", 4)] {
        let h = Habit::default();
        for kind in ["word", "sent"] {
            let (mut n, mut stolen, mut bad) = (0, 0, vec![]);
            for row in rows(kind) {
                let x = r.read(&row[col], &h);
                n += 1;
                if x.english_wins() || x.mixed_wins() {
                    stolen += 1;
                    if bad.len() < 10 {
                        bad.push(format!("{}={}", row[col], row[1]));
                    }
                }
            }
            println!("{name}: Chinese {kind} read as English {:.2}% of {n} [{}]", 100.0 * stolen as f64 / n as f64, bad.join(" "));
        }
        // English words people actually mix into Chinese; ranked list taken from the frequency file.
        let raw = std::fs::read_to_string(root().join("third_party/norvig/count_1w.txt")).map_err(|e| e.to_string())?;
        let common: Vec<&str> = raw
            .lines()
            .take(5000)
            .filter_map(|l| l.split('\t').next())
            .filter(|w| w.len() >= 3 && r.english.exact(w).is_some())
            .collect();
        let (mut top, mut near, mut bad) = (0, 0, vec![]);
        for w in &common {
            let x = r.read(w, &h);
            top += x.english_wins() as usize;
            near += (x.english > x.chinese - 4.0) as usize;
            if !x.english_wins() && bad.len() < 14 {
                bad.push(*w);
            }
        }
        let pc = |x: usize| 100.0 * x as f64 / common.len() as f64;
        println!("{name}: English words first {:.1}%, first or second {:.1}% of {} [not first: {}]", pc(top), pc(near), common.len(), bad.join(" "));
        // Chinese clause + English word + Chinese clause, paired up from the test files.
        let sents: Vec<_> = rows("sent").into_iter().filter(|x| x[1].chars().count() <= 7).collect();
        let (mut n, mut ok, mut bad) = (0, 0, vec![]);
        for (i, s) in sents.iter().enumerate() {
            let w = common[(i * 37) % common.len()];
            for tail in ["", sents[(i * 7 + 3) % sents.len()][col].as_str()] {
                let t = format!("{}{w}{tail}", s[col]);
                let x = r.read(&t, &h);
                n += 1;
                if x.mixed_wins() && x.mixed.is_some_and(|m| (m.1, m.2) == (s[col].len(), s[col].len() + w.len())) {
                    ok += 1;
                } else if bad.len() < 6 {
                    bad.push(format!("{}+{w}+{tail}", s[col]));
                }
            }
        }
        println!("{name}: English inside Chinese found {:.1}% of {n} [missed: {}]", 100.0 * ok as f64 / n as f64, bad.join(" "));
    }
    Ok(())
}

fn show(e: &Engine) -> String {
    let (page, h) = e.page();
    let list: Vec<String> = page
        .iter()
        .enumerate()
        .map(|(i, c)| if i == h { format!("[{} {}]", i + 1, c.text) } else { format!(" {} {} ", i + 1, c.text) })
        .collect();
    format!("{}  ({})\r\n{}", e.preedit().0, e.describe(), list.join(""))
}

/// A number from the environment, for experiments.
fn number(k: &str, d: f32) -> f32 {
    std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d)
}

/// Settings for experiments that every benchmark takes from the environment:
/// MACIME_WIDTH and MACIME_WIDTH1, sentences the model's own search keeps for spelled input and for
/// input with initials (0: no such search); MACIME_CUT, what a bare initial costs there; MACIME_WEIGHTS<i> = gram,dict,rime_rank,not_rime,model_only for choosing
/// among sentences, i = 0 fully spelled, 1 with initials, 2 four characters with initials, and a
/// sixth number, the weight of the model's guess that the text ends there. With MACIME_FEATS that
/// guess is worked out whatever its weight.
fn experiment(e: &mut Engine) -> Result<(), String> {
    e.beam_width = [number("MACIME_WIDTH", e.beam_width[0] as f32) as usize, number("MACIME_WIDTH1", e.beam_width[1] as f32) as usize];
    e.beam_cut = number("MACIME_CUT", e.beam_cut);
    e.ends_on = std::env::var_os("MACIME_FEATS").is_some();
    for (i, w) in e.sentence_weights.iter_mut().enumerate() {
        if let Ok(v) = std::env::var(format!("MACIME_WEIGHTS{i}")) {
            let p: Vec<f32> = v.split(',').map(|x| x.parse().map_err(|_| format!("MACIME_WEIGHTS{i}"))).collect::<Result<_, _>>()?;
            let (gram, dict, rime_rank, not_rime, model_only, end) = match p[..] {
                [a, b, c, d, f] => (a, b, c, d, f, w.end),
                [a, b, c, d, f, g] => (a, b, c, d, f, g),
                _ => return Err(format!("MACIME_WEIGHTS{i}: five or six numbers")),
            };
            *w = engine::decode::Weights { gram, dict, rime_rank, not_rime, model_only, end };
        }
    }
    Ok(())
}

/// How long the list takes after every letter, over `n` rows spread through a benchmark.
fn speed(kind: &str, scheme: &str, n: usize) -> Result<(), String> {
    let col = column(scheme);
    let mut e = Engine::new_with(&scratch(&format!("speed{}", std::env::var("MACIME_TAG").unwrap_or_default())), None, "mi_bench_ms")?;
    decoder_size(&mut e)?;
    experiment(&mut e)?;
    let all = rows(kind);
    let (mut took, mut before) = (vec![], vec![]);
    for r in all.iter().step_by((all.len() / n).max(1)).take(n) {
        e.reset();
        let t = Instant::now();
        e.set_context(&r[0]);
        before.push(t.elapsed().as_secs_f64() * 1e3);
        for c in r[col].chars() {
            let t = Instant::now();
            e.key(Key::Char(c));
            took.push(t.elapsed().as_secs_f64() * 1e3);
        }
    }
    for (what, v) in [("key", &mut took), ("context", &mut before)] {
        v.sort_by(|a, b| a.total_cmp(b));
        let at = |p: f64| v[((v.len() - 1) as f64 * p) as usize];
        println!("{kind} {scheme} {what}: n={} median {:.1} ms, 90% {:.1}, 99% {:.1}, most {:.1}", v.len(), at(0.5), at(0.9), at(0.99), at(1.0));
    }
    Ok(())
}

fn keys(args: &[String]) -> Result<(), String> {
    let mut e = Engine::new(&scratch("keys"), None)?;
    e.set_habit(Habit::default());
    for a in args {
        e.reset();
        // "看到158:ye": the letters after this text.
        let (before, a) = a.split_once(':').unwrap_or(("", a));
        e.set_context(before);
        let mut out = String::new();
        for c in a.chars() {
            let r = e.key(match c {
                '_' => Key::Space,
                '<' => Key::Backspace,
                '^' => Key::Enter,
                '+' => Key::Right,
                c => Key::Char(c),
            });
            out += &r.commit;
            if !r.handled {
                out.push(c);
            }
        }
        println!("{a}: committed「{out}」 habit {:+.1} {:+.1}", e.habit().scheme, e.habit().english);
        if e.composing() {
            println!("    {}", show(&e).replace("\r\n", "\n    "));
        }
    }
    Ok(())
}

fn interactive(scheme: Option<&str>) -> Result<(), String> {
    let mut e = Engine::new(&Paths::project(&root()), scheme)?;
    let mut text = String::new();
    terminal::enable_raw_mode().map_err(|e| e.to_string())?;
    let result = (|| -> std::io::Result<()> {
        loop {
            let body = if e.composing() { show(&e) } else { String::new() };
            execute!(stdout(), terminal::Clear(terminal::ClearType::All), cursor::MoveTo(0, 0))?;
            print!("直接打拼音，全拼、首字母、英文混着打都行。空格/数字选词，-/= 翻页，Ctrl+C 退出\r\n\r\n{text}|\r\n\r\n{body}");
            stdout().flush()?;
            let Event::Key(k) = event::read()? else { continue };
            if k.kind == KeyEventKind::Release {
                continue;
            }
            if k.modifiers.contains(KeyModifiers::CONTROL) {
                if k.code == KeyCode::Char('c') {
                    return Ok(());
                }
                continue;
            }
            let key = match k.code {
                KeyCode::Char(' ') => Key::Space,
                KeyCode::Char(c) => Key::Char(c),
                KeyCode::Enter => Key::Enter,
                KeyCode::Backspace => Key::Backspace,
                KeyCode::Esc => Key::Escape,
                KeyCode::Left => Key::Left,
                KeyCode::Right => Key::Right,
                KeyCode::PageUp | KeyCode::Up => Key::PageUp,
                KeyCode::PageDown | KeyCode::Down => Key::PageDown,
                _ => continue,
            };
            let r = e.key(key);
            text += &r.commit;
            if !r.handled {
                match key {
                    Key::Space => text.push(' '),
                    Key::Char(c) => text.push(c),
                    Key::Enter => text += "\r\n",
                    Key::Backspace => {
                        text.pop();
                    }
                    _ => {}
                }
            }
        }
    })();
    let _ = terminal::disable_raw_mode();
    println!();
    result.map_err(|e| e.to_string())
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let s: Vec<&str> = a.iter().map(String::as_str).collect();
    let r = match s.as_slice() {
        ["bench", schema, kind, scheme] => bench(schema, kind, scheme),
        ["flow", schema, scheme] => flow(schema, scheme),
        ["dump", schema, kind, scheme, k, out] => dump(schema, kind, scheme, k.parse().unwrap(), out),
        ["english"] => english(engine::detect::ABBREV),
        ["english", w] => english(w.parse().unwrap()),
        ["lmscore", ctx, cands @ ..] => lmscore(ctx, cands),
        // The first choice for each line of letters in a file, with nothing before it.
        ["first", file] => (|| -> Result<(), String> {
            let mut e = Engine::new_with(&scratch(&format!("first{}", std::env::var("MACIME_TAG").unwrap_or_default())), None, "mi_bench_ms")?;
            for l in std::fs::read_to_string(file).map_err(|e| e.to_string())?.lines() {
                e.restart_sessions()?;
                e.set_context("");
                e.set_habit(Habit::default());
                let last = l.len() - 1;
                for (i, c) in l.chars().enumerate() {
                    e.quiet = i < last;
                    e.key(Key::Char(c));
                }
                println!("{}", e.list_texts().into_iter().next().unwrap_or_default());
            }
            Ok(())
        })(),
        ["speed", kind, scheme, n] => speed(kind, scheme, n.parse().unwrap_or(50)),
        // Model scores of words (one per line in a file) with nothing before them.
        // The decoder's words for each stretch of letters, one line each.
        ["span-words", letters @ ..] => (|| -> Result<(), String> {
            let mut e = Engine::new_with(&scratch("spans"), None, "mi_bench_ms")?;
            if let Some(k) = std::env::var("MACIME_SPAN_KEEP").ok().and_then(|v| v.parse().ok()) {
                e.span_keep = k;
            }
            for l in letters {
                println!("{l}\t{}", e.span_words(l).join(" "));
            }
            Ok(())
        })(),
        ["predict", system, file, column, out, shard, shards] => {
            predict(system, file, column.parse().unwrap(), out, shard.parse().unwrap(), shards.parse().unwrap())
        }
        ["eflow", kind, scheme, half] => eflow(kind, scheme, half, "mi_bench_ms", engine::RERANK_MAX),
        ["eflow", kind, scheme, half, schema, max] => eflow(kind, scheme, half, schema, max.parse().unwrap()),
        ["deploy"] => {
            let p = Paths::project(&root());
            let t = Instant::now();
            Rime::deploy(&p.dll, &p.shared, &p.user, &p.build).map(|_| println!("deployed in {:.1}s", t.elapsed().as_secs_f64()))
        }
        ["spans", kind, scheme, out, shard, shards] => spans(kind, scheme, out, shard.parse().unwrap(), shards.parse().unwrap()),
        ["stats"] => stats(),
        ["replay", file] => replay(file),
        ["detect"] => detect(),
        ["keys", ..] => keys(&a[1..]),
        ["try"] | [] => interactive(None),
        ["try", scheme] => interactive(Some(*scheme)),
        _ => Err("usage: cli try [scheme] | keys <letters...> | bench <schema> <sent|word> <quan|flypy> | detect".into()),
    };
    if let Err(e) = r {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
