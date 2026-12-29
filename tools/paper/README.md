# tools/paper

Scripts for the paper's evaluation. Everything they download or write stays under `third_party/`
and `data/paper/`, which git ignores.

## Order

1. `fetch_wiki.py <day> <out.jsonl> [<before day>]`: new Chinese Wikipedia articles (simplified
   characters only), in batches of 50 per request.
2. `make_set.py`: `data/paper/{test,dev,tune}.tsv` and `manifest.json` (sources, counts, SHA-256).
3. `make_246.py`: `data/paper/c246.tsv` and the published outputs of other input methods.
4. `run.ps1 -Set <test|tune|dev|c246> -Systems <...> -Ways <...>`: runs `cli predict`, 6 processes
   of one thread each at below normal priority; `-Build` picks another build under `target/`, `-Rows` the first N per domain.
   With `MACIME_FEATS=1` it also writes what the engine chose from (`feats<name>.<way>.txt`).
5. `score.py <set> [system ...] [--against s] [--fold]`: top-1 and top-9 with 95% bootstrap
   intervals and McNemar's exact test, only over rows that every named system has.
6. `google.py`: Google Input Tools, sent only the letters of public test sentences, no context.

Tuning, never on the test set:
- `tune.py <name> [--extra label=file]`: from the feats files, how often the target is among the
  candidates of each source, and weights fitted by maximum likelihood (scored on held-out halves).
- `rescore.py`, `ngram.py`: other scores for the same candidates (another model; character n-grams
  counted from the PD, TP and LCCC training splits).
- `make_prefix.py`: `data/paper/prefix.tsv`, the tuning rows cut in the middle, as when the user has
  not typed the whole clause yet. What helps whole clauses must not hurt these.

Tried and left out: the model's guess that the text ends after a candidate (`[SEP]` or a mark that
closes a clause next; `MACIME_WEIGHTS0` sixth number). Whole clauses, held-out halves: 76.1% ->
77.3% (TP 64.0 -> 67.4); cut clauses: TP 69.9 -> 66.4, wiki 61.3 -> 58.8; and 20% slower.

## Rules

- The test set is run once per finished system. Settings are chosen on `tune.tsv` (same kinds of
  text, no shared clause) or `dev.tsv` (Tatoeba's even half).
- `wiki` holds only articles created after Evil-1 was published (2026-12-23), so the model cannot
  have read them.

## Sources and what may be passed on

| Data | Source | Licence | Pass on? |
|---|---|---|---|
| wiki | Chinese Wikipedia | CC BY-SA 4.0 | yes, with attribution |
| weekly | ruanyf/weekly (via rime-schema-compare) | not stated there | ask first |
| chat | LCCC (thu-coai) | see its terms | check its terms |
| pd, tp | Zhang et al. 2019 (Open Vocabulary Learning for Neural Chinese Pinyin IME) | not stated | no; point to the source |
| c246 | gaboolic/rime-schema-compare | not stated | no; point to the source |
| dev | Tatoeba | CC BY 2.0 FR | yes, with attribution |
| Evil-1 | huggingface.co/tsubaki39/Evil-1 | CC BY-SA 4.0 | yes, with attribution |

Scripts and ids can always be published, so that others can rebuild the sets themselves.
