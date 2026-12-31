# Asset Attribution

The files under `assets/` include selected bitmap/font assets and a versioned
static game catalog from the local WutheringWavesUID reference plugin:

- Source repository: https://github.com/xinxiuzhu/WutheringWavesUID
- Upstream project: https://github.com/tyql688/WutheringWavesUID
- Reference license: GPLv3 (`LICENSE` in this directory)
- README attribution: the original project credits Wuyi 无疑 for most design assets.

Copied files:

| Destination | Reference path | Purpose |
| --- | --- | --- |
| `assets/ui/bg.jpg` | `WutheringWavesUID/utils/texture2d/bg.jpg` | Card background |
| `assets/ui/logo_light.png` | `WutheringWavesUID/utils/texture2d/logo_small_1.png` | Light logo |
| `assets/ui/logo_dark.png` | `WutheringWavesUID/utils/texture2d/logo_small_2.png` | Dark logo |
| `assets/ui/avatar_mask.png` | `WutheringWavesUID/utils/texture2d/avatar_mask.png` | Future avatar clipping |
| `assets/ui/avatar_ring.png` | `WutheringWavesUID/utils/texture2d/avatar_ring.png` | Future avatar frame |
| `assets/ui/star_5.png` | `WutheringWavesUID/utils/texture2d/star_5.png` | Card rarity marker |
| `assets/ui/footer_black.png` | `WutheringWavesUID/utils/texture2d/footer_black.png` | Card footer |
| `assets/fonts/waves_fonts.ttf` | `WutheringWavesUID/utils/fonts/waves_fonts.ttf` | Chinese card text |
| `assets/catalog/catalog.json` | `WutheringWavesUID/utils/map/detail_json/{char,weapon,echo,sonata,material}/` | Full static game metadata |
| Catalog canonical names | `WutheringWavesUID/utils/map/CharId2Data.json` | Character names and Rover forms |
| Catalog aliases | `WutheringWavesUID/utils/alias/{char,weapon,echo,sonata}_alias.json` | Original name aliases |

The catalog manifest records the source revision, SHA-256 and counts. The initial
pack contains 64 characters, 124 weapons, 187 echoes, 37 sonatas and 228 materials.
`scripts/build_catalog.py` reproducibly rebuilds this pack from a local reference
checkout without reading player files or connecting to an API.

The Rust implementation does not use the reference Python runtime, Pillow drawing
code or dynamic expression evaluation. Player state and credentials are not part
of the static catalog.

The decoded catalog and builtin indexes share one immutable body across the host
and bundled helpers. SQL alias overlays remain separate for each plugin instance;
sharing does not skip manifest, checksum or version validation.

Startup prepares the catalog and numerical archives. Basic card images, fonts and
panel UI are installed and decoded on the first drawing request, then reused.
Wiki and AI knowledge projections are also prepared on demand and share public
documents. Concurrent requests do not duplicate initialization; failed drawing
asset initialization can be retried after repairing the managed files. Image/font
errors therefore appear on the first drawing request rather than during startup.

Daily character illustrations in `assets/artwork/` are copied byte for byte from
the reference installation's public `data/WutheringWavesUID/resource/role_pile/`.
The reference downloader identifies the resource repository as
`MoonShadow1976/WutheringWaves_OverSea_StaticAssets`. Although the installed names
end in `.png`, these 62 files contain WebP data; the new filenames reflect that
format. The manifest records the local source label, every file size and SHA-256,
and the 2 catalog IDs (1311, 1312) unavailable in that installation. No player or
custom images are bundled. `scripts/build_artwork.py --role-pile <directory>
--source-revision <label>` rebuilds the pack from those public resource files.

Shared custom artwork is supplied at runtime by administrators and is not bundled
with the plugin. Panel and stamina galleries are global per character, with
separate kinds. Image bytes live in
`data/WutheringWaves/assets/shared/<SHA-256>.img`; the selected host database stores
their dimensions, format, byte length, enabled state and stable gallery ID. A
gallery ID remains unchanged when its current content is compressed.

Uploads accept PNG, JPEG and WebP up to 8 MiB with dimensions from 1 to 4096 pixels
per axis. GIF input is decoded to its first frame and stored as PNG, subject to the
same resulting limits. The plugin performs full image decoding; the SDK inbound
reader only bounds bytes and identifies the supported format from its header.
Lossless WebP compression replaces a record only when it saves bytes and its
revision still matches. Removed and replaced content files are retained for
in-flight readers; no automatic orphan-file collection is provided.

`scripts/export_legacy_artwork.py` copies only the old
`custom_role_pile/<character>/<filename>` and
`custom_mr_role_pile/<character>/<filename>` galleries into an independent reviewed
import bundle. It records the exact source path, original file digest and the old
eight-character filename-derived ID. Import keeps those IDs as aliases and
preserves existing compression and deletion state. Global canvas images, avatars,
ranking images and other custom asset directories are outside this conversion.
See [the import guide](docs/LEGACY_IMPORT.md#共享角色图库的独立导入).

Panel images fit within 800×320 without cropping and move the card text downward;
stamina images fit within 350×490. Byte length, digest, format and decoded dimensions
are checked before use. A damaged gallery entry produces a visible card warning
and falls back to trusted bundled artwork. Database backups alone do not contain
these runtime images; retain the corresponding asset directory with the database.

The independent `assets/scoring/scoring.json` and `manifest.json` preserve 68
public scoring templates for 64 character IDs and three public condition files.
The exact whitelist includes 60 canonical `calc.json` files, seven named variants,
`default/calc.json`, and the 菲比 / 心 / 锁暝 condition files under the
reference inner `WutheringWavesUID/utils/map/character/` directory. Original
weights, skill factors, grade lists, thresholds and maxima are retained; conditions
become ordered typed chain / sonata equality rules. No user templates or condition
files, configuration, equipment, accounts or credentials are bundled.

The manifest records reference commit
`617a28a513ab172a4d7641bfe39675b981d77105`, every public source SHA-256, the
71-file digest, matching Catalog SHA-256, pack bytes / SHA-256 and counts. The pack
is 80,284 bytes with SHA-256
`e3ba1b0e8702d209df04df53a6731caf1997b4b9762b469bdf48f668a3c73f1f`.
Run `python3 scripts/build_scoring.py <reference repository or inner module>
--check` to reconstruct and compare without writing. The managed installation
uses both pack and manifest digests; updated bundled data requires rebuilding.
The existing GPLv3 license and source attribution above apply.

The independent `assets/damage/rover-source.json` and `manifest.json` record the
audited public-source provenance and closed support list for two solo Spectro
Rover entries (1501 / 1502). They do not duplicate numerical skill or equipment
data: those values continue to come from the existing Catalog. The supported
lists contain 28 swords, 184 registered first-slot echoes and 37 sonatas, evaluated
only for these two solo Rover rules. They are not a claim of complete equipment,
team, PK, abnormal-damage or other-character support.

The pack records exactly 18 public code paths under the reference inner
`WutheringWavesUID/` module, including `utils/map/damage/damage_1502.py`, the
damage attribute / abstract / dispatch definitions, the weapon / echo / sonata
registries, pure attribute preparation and ascension helpers, API models and the
old character renderer used to establish the double-call boundary. Each raw file
was compared with reference Git commit
`617a28a513ab172a4d7641bfe39675b981d77105`. No directory glob, player files,
configuration, credentials, original runtime imports or module initialization
are used. The existing GPLv3 license and attribution above also apply.

Pack format version 1 is 5,275 bytes with SHA-256
`487aa9f21065b8b3b3aaf4deb181b6b7c444d3ebd5a9ddeb41df1041856ce6f6`.
The 18-file digest is
`c5faa4ea5e9134a2026b7b7d014ce8ce1f8f5e4cf83f352d4bd08ab8741c1a96`,
and its bound Catalog SHA-256 is
`b9ae73ecce05bf2ac9f6f9d5a7357e79bfb2e3793d40622ead8091be504ba22d`.
`scripts/build_damage_rover.py <reference repository or inner module> --check`
reconstructs and compares the source pack without writing. Production validates
the bundled bytes, manifest and Catalog before sharing the immutable archive;
it does not execute Python or dynamic expressions.

The static Catalog contains 187 echoes, but the reference registry contains only
184 corresponding classes. IDs `6000171`, `6000172` and `6000173` have no original
registered conditional rule: the first-slot case is explicitly unsupported rather
than treated as a known no-effect rule. Known static properties in another slot
continue through the ordinary attribute path.

Independent synthetic damage fixtures verify another 254 exact public static
JSON files (2 roles, 28 swords, 187 echoes and 37 sonatas), for 272 committed
public paths in total. The source AST baseline calls each original damage entry
once per fresh context and records raw floating values plus the original
comma-grouped integer output. No new bitmap assets or original Pillow rendering
code are bundled by this damage pack. The new card displays the two damage
results with two decimal places; this display choice does not change the source
formula or imply complete original artwork equivalence.

The additive `assets/damage/sanhua-source.json` and `sanhua-manifest.json`
preserve Sanhua's six public entries (1102), their exact display order, skill
kinds / rows, actions, formal group flags and declared default team. The sealed
Rover pack and manifest remain byte-identical. Numerical skill / equipment
parameters remain in the existing Catalog; no new bitmap assets are introduced.

The new format-1 pack is 6,301 bytes with SHA-256
`c54869dd4eead0de1b2ce085dd9137b309537d085a3925700e2bfb187dcf8ea1`.
Its 19 named public code files are tied to commit
`617a28a513ab172a4d7641bfe39675b981d77105`, including
`utils/map/damage/damage_1102.py`, `utils/damage/register_char.py`, the shared
attribute / abstract / dispatch and equipment definitions, pure preparation /
ascension helpers, API models and the old renderer. The 19-file digest is
`565ba7351127be1e56652e318250c62248a8c33353bf2bf0caed07304ad5fea4`;
the bound Catalog SHA-256 remains
`b9ae73ecce05bf2ac9f6f9d5a7357e79bfb2e3793d40622ead8091be504ba22d`.
The same existing GPLv3 license and source attribution above apply.

`python3 scripts/build_damage_sanhua.py <reference repository or inner module>
--check` reconstructs and compares both additive files without writing. It also
checks all six metadata declarations against literal source AST statements; it
does not execute reference module initialization or damage formulas. Runtime
checks the pack bytes, SHA, counts, source revision and matching Catalog.

Independent synthetic goldens additionally compare 351 precisely named public
JSON files (1102 / 1505 / 1205, all 124 weapons, 187 echoes and 37 sonatas) with
that Git revision, for 370 exact public paths including the 19 code files. These
JSON values are already in the Catalog and are not duplicated into the source
pack. Loading all 124 weapon records supports verified teammate parameter lookup;
it does not claim every weapon's teammate usage is implemented. The owned
Sanhua closure is 28 swords, 184 registered first-slot echoes and 37 sonatas;
three unregistered first-slot IDs remain explicitly unsupported.

The independent baseline selects audited pure definitions, inserts synthetic
DTOs, calls each original body once per fresh seed and bounds numeric arithmetic.
It includes 6,516 cases with SHA-256
`52f1f828a7424d879f23baa873a359665473706e1c81712bc5e37576acfb820f`.
Explicit Solo for entry 6 suppresses only its default-team installation and uses
the exact delegated source body with its original formal group flag. No player
files, configuration, credentials, directory glob, original runtime import,
network or user equipment are read. Synthetic duplicate echoes and properties
are not assertions about server-legal rolls. The source-only reconstruction and
exact Git SHA checks remain separate from runtime evidence. The completed
Cargo / PNG / native-handler results are recorded in the passed checkpoint at
`target/wwuid-migration-verification/sanhua-team/` under the Nuono workspace.
All eleven final PNGs match the digests of the images previously viewed at
original resolution. Static provenance alone does not establish runtime
behavior or original artwork equivalence.


The additive `assets/damage/thermal-cohort-h-{source,manifest}.json` pack
records the complete 19 pinned Changli, Brant and Lupa entries, including
Changli's three independent combined components and the declared default teams.
It is built by `scripts/build_damage_thermal_cohort_h.py` from public files in
the inner WutheringWavesUID business package at the same fixed revision
`617a28a513ab172a4d7641bfe39675b981d77105`; exact source paths and digests are
recorded in the pack. Earlier damage packs and source archives remain unchanged.

`assets/develop/{experience,manifest}.json` records the pinned public cultivation
experience constants extracted by `scripts/build_develop.py`.
`assets/update/{history,manifest}.json` records 18 complete public commit subjects,
timestamps and SHAs selected from that revision's first 40 commits by
`scripts/build_update_history.py`. This is upstream source history, not the
Nuono plugin's release history. Runtime use verifies the bundled manifests and
does not invoke Python or Git. The source project's GPLv3 attribution and license
continue to apply; no account, credential or player data is included.


The additive `assets/damage/spectro-cohort-i-{source,manifest}.json` pack records
22 complete pinned Jinhsi, Phoebe and Zani entries and their declared default
teams. `scripts/build_damage_spectro_cohort_i.py` extracts the inner business
package's public definitions at revision
`617a28a513ab172a4d7641bfe39675b981d77105`. The pack is 56,798 bytes with SHA-256
`c7bfb11e06bdca42e9488564dd7d80161b71737515953d792039fe8ee119e949`;
the 21 exact public source paths have aggregate digest
`253905ebceb42e3f3e0ada7546ddfabfbc707ffe1ba59e5d2c572e1a706a80e9`.
The holder support sets cover 24 broadblades, 22 gauntlets, 28 rectifiers,
184 registered first-slot echoes and 37 sonatas. These are specific holder
purposes, not an assertion of arbitrary teammate equipment support.

`assets/teamconfig/{source,manifest}.json` preserves the same revision's public
teammate declarations from nine exact source files, extracted by
`scripts/build_teamconfig.py`. It contains 64 registered character IDs (including
inherited traveler declarations), 23 states, two ordered conditional equipment
cases, 199 character effect branches and 48 equipment branches. The 37 equipment
declarations comprise 15 sonatas, eight echoes and 14 weapons. The source pack is
147,845 bytes, SHA-256
`2016326e85855beeffb9ae9bf110808716056d7bac704ee44ac6ab202e63e8b0`.
This archive describes public source rules; actual Nuono calculation purposes
come from the installed Rust executor. It contains no user files or credentials,
does not run original module initialization, and is independent of runtime
numeric, image, API and database regression evidence. The source GPLv3 license
and attribution continue to apply. Existing archives remain unchanged.


The additive `assets/damage/glacio-cohort-j-{source,manifest}.json` pack records
the seven pinned Lingyang (1104, one entry) and Carlotta (1107, six entries)
entry points, their ten internal rule branches, and the declared default teams.
It preserves ordinary damage, rounded-component combined totals, and independent
split results as distinct source behaviors; split results have no synthetic total.
The manifest records two combinations with seven components and one split with
two results. `scripts/build_damage_glacio_cohort_j.py` reads the exact public
inner-business-package paths at revision
`617a28a513ab172a4d7641bfe39675b981d77105`, without original runtime imports or
player / credential files. The pack is 35,340 bytes, SHA-256
`da1fc02f834565b879e74eecb5a4c14421b4721cc5d288b2429399343dca1b2c`;
its 20 exact public code paths have aggregate digest
`0d6f017c468e5ec61c209fbd8c7e1d4983a2526359958dfe8b61fe4e7796f0d9`.
The unchanged Catalog digest is
`b9ae73ecce05bf2ac9f6f9d5a7357e79bfb2e3793d40622ead8091be504ba22d`.
Holder support covers 22 gauntlets, 22 pistols, 184 registered first-slot echoes,
three explicitly unsupported first-slot echoes and 37 sonatas, plus two declared
teammates and one restricted teammate weapon purpose. Existing packs remain
unchanged; the source GPLv3 attribution and license continue to apply.

The new global scoring configuration stores typed templates, ordered conditions,
version snapshots and reviewed import receipts in plugin database migration 21;
it does not replace or rewrite the bundled 68-template public scoring archive.
The original `condition-user.json` files were global character configuration,
not per-player data. `scripts/export_global_scoring.py` is an explicit-file
portable export tool with administrator-selected character IDs, profiles,
conditions, selection-key mapping and fallback. It does not scan directories or
evaluate expressions; it requires a new output file, followed by human review
and confirmed import. Only its syntax has been checked; it has not been executed,
and no old user configuration has been read or imported during this implementation.

Public holding / tower / slash rates use the real third-party GET endpoints
`/api/waves/hold/rates`, `/api/waves/abyss/appear_rate` and
`/api/waves/slash/appear_rate`, with the configurable base defaulting to
`https://rank.kokos.icu`. These live aggregate samples are distinct from pinned
assets and from group, bot or global leaderboards. They require no player
credentials or Bearer and do not download original remote ranking artwork.
Unknown and empty records are retained as such. This J + K / configuration /
rate / refresh batch passed `cargo check --lib --locked --offline` after fixing
one SDK import-path error from the first attempt; the necessary recompile took
46.36 seconds, with no SDK change. This was two compile attempts, not a first-pass
success. Tests, database / SQL, image, numeric, real legacy-data and HTTP checks
have not been run for this batch. Library compilation, source manifests and
local formatting do not establish runtime, database, numeric or artwork equivalence.

The additive `assets/damage/atk-aero-cohort-k-{source,manifest}.json` pack
records Camellya (1603, five entries) and Ciaccona (1407, two entries), seven
original entry points and seven ID mappings. Its portable builder is
`scripts/build_damage_atk_aero_cohort_k.py`. At the same pinned public revision
and unchanged Catalog digest, the pack is 20,091 bytes with SHA-256
`6836fbc47aa3fe31c0626c122bc1ced93d4c0bdcdb8ff99ecb05a639d360a4c2`;
its 20 exact public code paths have aggregate digest
`33a9bf695c24e0ab41262db244e4782256199846ffff1f57af475188c8990fdb`.
The support sets cover 28 swords, 22 pistols, 184 registered first-slot echoes,
three unsupported first-slot echoes and 37 sonatas, with three restricted
teammates and one teammate weapon purpose. Ciaccona's source Aero Erosion state
is set at its earliest original position; no new public outcome shape is added.
Roccia is supported only as Camellya's declared default teammate, retaining the
source fixed-attack window (0–200, default 200), C2 0.1 × 4, independent normal
and Havoc outro branches, Moonlit Clouds / Impermanence Heron and no weapon.
Roccia's own four entries and arbitrary team overrides remain pending.
Earlier packs and GPLv3 attribution remain unchanged. At the J + K development
checkpoint, calculation coverage was 156 / 324 original entries and 173 / 345
ID mappings, with 168 / 172 remaining; these are historical scope counts, not
a whole-plugin completion percentage or successful runtime validation.


The additive `assets/damage/heavy-cohort-l-{source,manifest}.json` pack records
Augusta (1306), nine complete source entry points and nine ID mappings. Its
portable builder is `scripts/build_damage_heavy_cohort_l.py`. At public revision
`617a28a513ab172a4d7641bfe39675b981d77105`, with the unchanged Catalog digest,
the pack is 42,710 bytes, SHA-256
`420cc324d8f7f20048b389de2bc43def5bbf466664fd8cd2d0c8d1610a02d8e6`;
the 19 exact public code paths have aggregate digest
`5b682f172cbcca46c2f4927f15bca5039b75eda672ad3dc3d9f844d3c38e7498`.
It retains the original crit-rate overflow positions and floating-point order,
24 longblades, 184 registered / three unsupported first-slot echoes, 37 sonatas,
three restricted default teammates and two teammate weapon purposes. Yuno's R0
is allowed only in the declared default, unarmed teammate purpose; arbitrary
overrides remain pending. Earlier packs and GPLv3 attribution are unchanged.
At the L checkpoint, calculation coverage was 165 / 324 source entries and
182 / 345 ID mappings, with 159 / 163 remaining; this is historical calculation
scope, not a whole-plugin completion percentage.

Group character holding rates are independent aggregates of the current exact
native group / bot route and saved panels, not downloaded public sample assets.
They retain the source's distinct cached-UID denominator, chain distributions,
missing-panel and historical evidence. No full character JSON, remote images,
new table or migration is needed. The current schema has no explicit marker for
an imported empty rawData file; such UID samples are excluded until that evidence
can be represented, rather than invented as known-empty caches.

The six gacha leaderboards use only the source character / weapon event pools
(1 / 2). Local group / bot data is isolated by full native registry, bindings and
policy; same-UID datasets are selected within that authorized scope and never
spliced. Third-party global rankings use the actual POST JSON endpoint
`/top/waves/gacha/rank`, 20 rows per page and pages 1–10, with a separate managed
`rank_service_token` Bearer and the configurable `rank_base_url`. Local-only or
partial remote supplementation is labeled; neither is a substitute for a global
query or a complete global population. No player history is uploaded by querying.
At that L checkpoint, remote artwork, character / total leaderboards and private
upload linkage remained pending; the new total-ranking branch is described below.
Secrets are database-managed, not bundled assets or ordinary TOML.

This L / group holding / gacha ranking / automatic-panel-refresh batch passed
`cargo check --lib --locked --offline` after four compile-time wiring fixes.
The first attempt exited 101; the necessary recompile exited 0 in 50.13 seconds
without warnings. This was two attempts, not a first-pass success. No tests,
PostgreSQL / SQLite or SQL checks, PNG, numerical, real legacy-data or live HTTP
checks have been run for this batch. Library compilation and source manifests
do not establish runtime, database, numeric or artwork equivalence.

After compilation, obsolete group aliases and the pending-group guard / help
text were removed from the public-rate command; the separate group-holding
module owns those aliases. This small cleanup was locally formatted and was
not followed by another Cargo run; the development checkpoint records that
post-compilation boundary separately.


The additive total-training leaderboard branch uses the pinned public protocol
from `wutheringwaves_rank/draw_total_rank_card.py`, the two aliases in its
`__init__.py` and the typed TotalRank definitions in `utils/api/wwapi.py`.
It queries the actual POST JSON endpoint `/top/waves/total/rank`, 20 rows per
ranking page, with the independent managed `rank_service_token`. The original
`utils/util.py::get_version` reads protocol version `3.7.0` from `version.py`;
this is distinct from the new Rust crate version. The same correction is applied
to gacha ranking requests. No new static artwork or private player pack is made.
The server supplies total scores and all per-character scores; known top-ten
summaries retain a separate full-detail view, unknown / zero / empty values are
not combined and no total page count is invented. No account data is uploaded,
no QQ avatar is fetched and the leaderboard is not replaced by local scoring or
companion points. Earlier packs and GPLv3 attribution remain unchanged.

The additive `assets/damage/atk-phantom-cohort-m-{source,manifest}.json` pack
records Chisa (1508, five entries: four damage and one Attack-based healing) and
Qiuyuan (1411, four entries: two Heavy and two Phantom damage). At the same
pinned public revision and unchanged Catalog digest, the pack is 39,303 bytes,
SHA-256 `1d19d3772a79b14bbdf2c3a144c3ecbdde64b170a704169795c7b021f06b2f8f`.
Its 20 exact public code paths have aggregate digest
`ca8418d7bdb3a961197d53982f9524ef6a0f65c450229b50122acc66960bf687`.
The pack separately preserves ranking-entry metadata from 60 source modules,
64 IDs including four gender aliases, and 61 exact ranking paths with digest
`c3290a41a6ed0eaf55550396ce004fcf47cf6336cc9456181ef3c83c662ad706`;
the two source digests intentionally cover different scopes. Its portable builder
is `scripts/build_damage_atk_phantom_cohort_m.py`, usable against either the outer
repository or inner business directory. The support sets are 24 longblades,
28 swords, 184 registered / three unsupported first-slot echoes, 37 sonatas,
three restricted default teammates and two teammate weapon purposes.
Default / Solo retain source entry assumptions; arbitrary overrides remain
pending. The builder's single `--check` and local formatting are preparation
checks, not numeric or runtime validation. Earlier packs and GPLv3 attribution
remain unchanged. At the M checkpoint, calculation coverage was 174 / 324 source
entries and 191 / 345 ID mappings, with 150 / 154 remaining; these historical
calculation counts were not a whole-plugin completion percentage.

The character leaderboard branch uses the source's designated per-role ranking
entry, preserving the explicit ordinal metadata above instead of choosing a
locally stronger or easier calculation. Group scores come from saved current
and historical panels in the exact authorized native group and bot route; the
original array order cannot be recovered for opposite-gender forms, so a single
real detail is selected by current-roster membership, latest check time, then
smaller actual ID. Pending / unknown / locked entries and split outcomes without
a single comparable value are reported as missing, not fabricated zero scores.
Healing and shield results retain their actual type under the source's damage
leaderboard name. This does not establish full per-character ranking coverage.
Third-party character rankings query the actual POST JSON `/top/waves/rank`,
rank types 1 / 2 and 20 rows on pages 1–5, with the separate managed service token
and source protocol `3.7.0`; no raw panels are uploaded. No QQ avatar or remote
ranking artwork is fetched. Earlier source attribution and asset packs remain
unchanged, with no new private-player pack or static image claim.

The M / character / total-ranking batch is implemented and frozen. Its sole
`cargo check --lib --locked --offline --target-dir ../../target` attempt exited 0
(session 44617), finishing in 1 minute 34 seconds without warnings. Tests,
database / SQL, numerical, PNG, real legacy-data and live HTTP checks have not
been run for this batch. Library compilation, source manifests and local
formatting are not runtime or artwork-equivalence evidence. The development
checkpoint is under the framework target directory at
`wwuid-migration-verification/atk-phantom-m-character-total-ranks/development-checkpoint.json`.
No SDK, framework, business schema or migration was added in that M batch.


The additive `assets/damage/atk-phantom-cohort-n-{source,manifest}.json` pack
records 洛瑟菈 (1109, seven entries) and 嘉贝莉娜 (1208, eight entries), preserving
the source twenty-level skills, ordered effects and declared default teams.
At the same pinned public revision `617a28a513ab172a4d7641bfe39675b981d77105`
and unchanged Catalog digest, the pack is 43,597 bytes with SHA-256
`841a12f3118869560c2b518fab9ac62ad90c5885575881a2c0c39f4a855cd6c5`.
The 20 exact public code paths have aggregate digest
`71863ea990ffedfede13ea83e83b95d095ebc9807353517ccb9ab42de484b084`.
Its portable builder is `scripts/build_damage_atk_phantom_cohort_n.py`;
one `--check` and local formatting have completed, without numeric or runtime
validation. The support sets are 28 rectifiers / 22 pistols, 184 registered /
three unsupported first-slot echoes, 37 sonatas, three restricted teammates and
three teammate weapon purposes. Default / Solo preserve source assumptions;
arbitrary overrides remain pending. The source ranking ordinals are 1109 entry
5 and 1208 entry 2. No new outcome shape or artwork is claimed. The M Phantom
plan-validator whitelist omission was corrected in production code during this
batch; the M asset bytes remain unchanged and earlier library compilation had
not validated runtime archive construction. Earlier packs and GPLv3 attribution
remain unchanged. At the N checkpoint, calculation coverage was 189 / 324 source entries and
206 / 345 ID mappings, with 135 / 139 remaining, not whole-plugin completion.

The personal-training and explicitly submitted group / bot-training branch is
based on the same fixed public `wutheringwaves_charlist/{__init__,draw_char_list}.py`,
`wutheringwaves_grouprank/{__init__,train_group_rank}.py`, source scoring helpers
and NORMAL_LIST. No player pack, remote avatar or new artwork is bundled.
Personal reports retain fifteen cached roles per logical page with all physical
pages, source-descending total accumulation and score >=175 without a five-piece
admission gate. Historical saved panels remain in scope; unknown and uncached
records are not fabricated zeros. The stored submission contains all cached-role scores, not just the selected
fifteen-role page. Explicit own-bound UID peeks never submit.
Group / bot queries can actively submit a complete positive actor sample for the
first time, while other members retain their last submitted score and revision.
Rendering or delivery failure after an actor commit does not roll that commit
back. A zero group refresh keeps an older positive record; an explicit personal zero
submission exits the positive leaderboard. No private panels are uploaded.
Version 22 adds `ww_training_submissions` / `ww_training_roles` and relational
cache-proof metadata, integrated with ownership / UID lifecycle rather than a
second raw account JSON store. Existing migrations and source assets are retained.

This N / training batch is implemented and locally formatted. The first
coordinated library compilation (session 59337) exited 101 with two wiring
errors: training group registration passed the resolved owner rather than its
storage-key string, and the N plan referred to Finish rather than ConfigureFinish.
Both were corrected; the necessary recompile (session 79951) exited 0 in
54.47 seconds without warnings. This was two attempts, not a first-pass
success, and production source did not change after that successful compile. No tests, PostgreSQL / SQLite or SQL
checks, PNG, numerical, real legacy-data or live HTTP checks have run for this
batch. No SDK or framework dependency changes are added. Source manifests and
formatting do not establish runtime, numeric or artwork equivalence. Legacy
training-record import, original visual assets and private upload linkage were
pending at that checkpoint; subsequent historical import is described below.
The full migration goal is unfinished. The development checkpoint is
under the framework target directory at
`wwuid-migration-verification/atk-phantom-n-training/development-checkpoint.json`.


The additive `assets/damage/defense-life-cohort-o-{source,manifest}.json` pack
records 莫宁 (1209, seven entries: two Defense-based healing and five
Defense-based Liberation damage) and 景燃 (1212, eight Heavy entries).
At the same pinned public revision `617a28a513ab172a4d7641bfe39675b981d77105`
and unchanged Catalog digest, the pack is 56,785 bytes with SHA-256
`dfcc86eb5f483ca9758494665dd3804f68631afb05bf6c692a67abb13b2ca1ef`.
Its 20 exact public code paths have aggregate digest
`a95d3c96f7f229f043409945141abae9d6ccbc796789b9e4450a9d8cabb02164`.
The portable builder is `scripts/build_damage_defense_life_cohort_o.py`;
its single `--check` and local formatting have completed, without numeric or
runtime validation. Support sets are 24 longblades, 184 registered / three
unsupported first-slot echoes, 37 sonatas, six restricted teammates and five
teammate weapon purposes. Defense-healing preserves the source Phase without
adding Finalize; Defense damage captures its basis after Echo / Weapon effects,
while the Heavy entries retain the pre-team Life snapshot and fractional
Tune-Strain values. Source ranking ordinals are 1209 entry 3 / 1212 entry 4.
Default / Solo retain formal source assumptions; arbitrary overrides remain
pending. No new outcome shape or artwork is claimed. Earlier packs, source
attribution and GPLv3 licensing remain unchanged. Calculation coverage at the O checkpoint
was 204 / 324 source entries and 221 / 345 ID mappings, with 120 / 124 remaining;
these are calculation-domain counts, not whole-plugin completion.

The additive `scripts/export_legacy_training.py` and legacy-training application
use three exact public code files at the same source revision:

| Public source path | SHA-256 |
| --- | --- |
| `WutheringWavesUID/wutheringwaves_grouprank/models.py` | `f4e523faa8915afdc1963c4d4161311580db403c460c212e6c5f05c4d5320df2` |
| `WutheringWavesUID/wutheringwaves_grouprank/train_group_rank.py` | `759d547184bdc9f206094901911d2a626dbe46c9eb1f8f23fb441813f9d1315a` |
| `WutheringWavesUID/wutheringwaves_charlist/draw_char_list.py` | `9db09650010cce0b4bbdcd9d6e0c39911d8526b529799f2e3a9c1feabb012581` |

Those code hashes describe source rules, not player records. The optional
operator-created offline package separately hashes the explicitly selected
training rows, complete package bytes and native-owner mapping file. SQLite
uses read-only/query-only snapshot access; a main-file hash is not asserted to
cover a WAL snapshot. Original totals, zero values, complete child order and
repeated role entries remain historical data, without invented current grading,
equipment, cache proofs, scoring revision or original submission time. Imported
history participates in the actual authorized group / bot board, with its own
reviewed provenance and distinct import time. No private-player pack is bundled,
no real old database or user data was read during development, and no remote
avatar, upload or new artwork is added. Version 23 adds nullable historical
metadata and reviewed-import receipts / allocations; earlier migrations are
retained. The exporter was checked only by `ast.parse`, not executed.

This O / reviewed-training-import batch is implemented and frozen. The first
coordinated library compile (session 26675) exited 101 with one E0308 and a
duplicate match warning; two minimal source corrections were followed by the
necessary recompile (session 56852), which exited 0 in 47.60 seconds without
warnings. Both attempts used
`cargo check --lib --locked --offline --target-dir ../../target`. This was two attempts, not a first-pass success. Tests or test-target
compilation, PostgreSQL / SQLite or SQL, numeric, PNG, platform, real legacy
data / exporter execution, live HTTP and framework checks have not been run. Source manifests and local
formatting do not establish runtime, numeric or artwork equivalence. No SDK,
framework or dependency change is added in this batch. The full migration goal
remains unfinished. The development checkpoint is recorded by Root under the
framework target directory at
`wwuid-migration-verification/defense-life-o-legacy-training/development-checkpoint.json`.


The additive `assets/damage/tune-cohort-p-{source,manifest}.json` pack records
爱弥斯 (1210, seven entries), 达妮娅 (1211, eight) and 琳奈 (1509, six),
at the same fixed public revision `617a28a513ab172a4d7641bfe39675b981d77105`
and unchanged Catalog digest. The source pack is 74,017 bytes with SHA-256
`6607840f2261c0189050890372f7ed9c86e27a08b4f5649e9640d736780b4270`;
its 21 exact public code paths have aggregate digest
`4fab6eaba294fe31cf5fe4462d708dcb5aff69463c4fa0ad8868b562dc372236`.
The portable builder is `scripts/build_damage_tune_cohort_p.py`; one `--check`
and owned-file formatting have completed, without Rust numerical validation.
Support sets are 28 swords, 22 pistols and 28 rectifiers, 184 registered / three
unsupported first-slot echoes, 37 sonatas and five restricted teammates / five
teammate weapon purposes. All source skill levels, conditional kinds and
Default / Solo assumptions remain explicit; arbitrary Overrides are pending.
No new public outcome shape, user dataset or artwork is added. The O
Defense-healing type guard omission was corrected without changing earlier
assets or formulas; that source correction is not a numerical test result.
Calculation coverage at that P checkpoint was 225 / 324 source entries and 242 / 345 ID
mappings, with 99 / 103 remaining, solely for the calculation domain.

The new personal challenge-save and local group / current-bot ranking branch
follows the fixed public business files
`WutheringWavesUID/wutheringwaves_grouprank/{__init__,endless_group_rank,models}.py`,
`WutheringWavesUID/wutheringwaves_rank/{__init__,matrix_rank}.py`,
`WutheringWavesUID/wutheringwaves_abyss/{draw_slash_card,draw_matrix_card}.py`
and `WutheringWavesUID/utils/api/model.py`. Source rules select the first
challenge 12 / mode 1 record, preserve positive Endless and valid zero Matrix
semantics, and query saved scores without refreshing actors or other players.
Ordered actual teams, roles, buffs, nullable slots and independent repeated
role-icon slots are stored in version 24 relationship tables, without a second
full response JSON. Source metadata addresses remain bounded and are neither
downloaded nor rendered as remote artwork. Equal-score source database order
cannot be reconstructed; stable local ordering and duplicate-UID selection are
explained in the report. Public remote challenge boards / supplement pages,
private uploads and old challenge-score import remain pending. No real player
files, credentials or old database were read during development, and no SDK /
framework dependency change is added. Existing assets, attribution and GPLv3
licensing remain intact.

This P / local-challenge batch is implemented and locally formatted. The first
coordinated library compilation (session 10692) exited 101 with one E0505 in the
DAO retained-score branch. A single-file correction directly awaited the old
record query; the necessary recompile (session 76710) exited 0 in 57.33 seconds
without warnings. Both attempts used
`cargo check --lib --locked --offline --target-dir ../../target`; this was two
attempts, not a first-pass success. No tests or test-target checks,
PostgreSQL / SQLite or SQL, numerical, PNG, platform, real legacy data, live
HTTP or framework checks have run for this batch. Pack checks and source
formatting do not establish runtime, numerical or artwork equivalence. The
complete migration goal remains unfinished. The development checkpoint is
under the framework target directory at
`wwuid-migration-verification/atk-thermal-spectro-p-challenge/development-checkpoint.json`.

The additive `assets/damage/tune-spectro-aero-q-{source,manifest}.json` pack
records 陆·赫斯 (1510, ten entries) and 清宵 (1413, ten entries) at the
same pinned public revision and unchanged Catalog digest. The source pack is
93,705 bytes with SHA-256
`75237c2bd5a4fd2d189dd76d69d60d0c198fc02c9200e8d1c9c95c1e5feb850e`;
its 20 exact public code paths have aggregate digest
`3e2dd84791f2080e605df9265165dee3d115bdba05569b2acf116370964b40e1`.
The portable builder is `scripts/build_damage_tune_spectro_aero_q.py`.
Owned-file formatting and its single `--check` completed, without Rust numeric
or runtime checks. Support sets are 28 swords / 22 gauntlets, 184 registered /
three unsupported first-slot echoes and 37 sonatas, with three restricted
teammates / three teammate weapon purposes. Source response additions,
resource captures, the locked 400% entry and Default / Solo assumptions remain
explicit; arbitrary Overrides are pending. Weapon 94 is a source no-effect for
these entries; no extra effect is inferred from its description. The authorized
compatibility correction removes N's duplicate final ConfigureFinish without
changing its selectors or old pack. There is no new public outcome shape or
artwork. At this Q checkpoint, calculation coverage was 245 / 324 source
entries and 262 / 345 ID mappings, with 79 / 83 remaining; this is not
whole-plugin completion.

The real remote challenge-board branch follows the same fixed public revision
`617a28a513ab172a4d7641bfe39675b981d77105`, specifically
`WutheringWavesUID/wutheringwaves_rank/{__init__,matrix_rank,slash_rank}.py`,
`WutheringWavesUID/wutheringwaves_abyss/{__init__,draw_slash_card,draw_matrix_card,draw_abyss_card}.py`
and `WutheringWavesUID/utils/api/wwapi.py`. It uses the source JSON POST rank
protocols and plugin protocol version 3.7.0, not an invented game version.
Remote-only Endless / Matrix total boards retain all returned records and
nullable fields. Current Matrix group / bot supplementation uses the complete
authorized UID scope with local priority, explicit-zero protection and no
cross-server UID guessing; previous-period boards remain local. Third-party
identifiers are displayed without resolving them to local owners. Returned
icon URLs remain text; QQ avatars and remote artwork are not downloaded.

The explicit own-bound upload commands retain the original three challenge
payload protocols, with `rank_upload_enabled` disabled by default. Enabling it
allows user-selected uploads rather than implicit uploads during ordinary
queries. Real role / chain data is required; no user tokens, private scoring
files, real legacy databases or player datasets are bundled. The independent
managed service secret is not a Kuro credential. Requests are not automatically
retried, and HTTP status / optional response code do not establish acceptance
into a leaderboard. Local saving and external posting are independent.

This Q / remote-challenge / explicit-upload batch is implemented and frozen.
The only coordinated
`cargo check --lib --locked --offline --target-dir ../../target`
(session 12389) exited 0 in 1 minute 05 seconds. It emitted one deprecation
warning for `AtomicUsize::fetch_update` in `upload.rs:142`, with `try_update`
suggested. The compiled frozen source is retained; replacement is deferred to
the next development batch rather than rerunning the compile for that warning.
This is one attempt, not a warning-free result.
Tests or test-target compilation, PostgreSQL / SQLite or SQL, numeric, PNG,
platform, real legacy data and live HTTP checks have not run. Earlier compile
and artwork evidence remains historical and is not evidence for this batch.
No schema / migration, SDK or framework dependency change is added. The
development checkpoint directory is under the framework target at
`wwuid-migration-verification/atk-tune-q-remote-challenge/development-checkpoint.json`.
Existing source attribution and GPLv3 licensing remain unchanged. At this Q checkpoint, historical challenge-score import, other private upload
branches and original artwork remained pending; subsequent history import is
recorded below. The complete migration goal is unfinished.

The additive historical challenge importer and portable
`scripts/export_legacy_challenge.py` follow eight exact public code files at
revision `617a28a513ab172a4d7641bfe39675b981d77105`: the inner
`wutheringwaves_grouprank/{models,__init__,endless_group_rank}.py`,
`wutheringwaves_abyss/{draw_slash_card,draw_matrix_card}.py`,
`utils/database/models.py`, `utils/api/wwapi.py` and `version.py`. The package
records each path and SHA-256. These establish the reviewed reader schema and
loss limitations, not the unknown version or time that produced legacy rows.
SQLite export uses only an explicitly selected read-only snapshot of the known
three-table challenge rows; a JSON interchange is explicit, not an invented
old JSON store. Original score, signed/default fields, missing metadata,
partial highest Matrix team and repeated role occurrences are preserved.
Explicit full Native owner / UID / server mappings, source and package
digests, conflict policy and current target revisions form the import seal.
No image, account credential, current cache proof or observation timestamp is
fabricated from these historical records. The real local challenge boards can
show reviewed history with its source and separate import time. The v25
receipt/allocation lifecycle prevents replay from restoring later changes.
No SDK or framework dependency, source pack rewrite or remote artwork is added;
existing attribution and GPLv3 licensing are unchanged. Implementation and
local formatting are complete. This R / history-import batch passed its sole
coordinated library compilation (session 84359, 1 minute 10 seconds), with
one unused `OnConflict` import warning and no compiler error, correction or
recompile. Existing migrations 1–24 pass the static byte guard, but v25 has
not been executed. The exporter received only an `ast.parse` syntax check
and has not run; eight exact public Git path hashes match the embedded list.
No tests or test-target, SQL / PostgreSQL / SQLite, numeric, PNG, platform,
real legacy data or live HTTP validation has been performed for this batch.

The additive R pack `assets/damage/hack-havoc-cohort-r-{source,manifest}.json`
records 丽贝卡 (1308, six entries), 露西 (1511, seven) and 秧秧·玄翎
(1610, seven), at the same pinned public revision and Catalog binding. The
source pack is 72,612 bytes, SHA-256
`8677ccab98f1275e4c20b1f7976d2e478119a7024ed89214c6598630829dfb7e`;
21 exact code paths have digest
`3301990f0143bbaa46dbfff5ed25f88d8d7adedda97b0d2651869be64716a6f3`.
The 676-byte manifest has SHA-256
`d2f72286add5e84c658a3cc3c5a9df811897cea2b0b633459c33eca21c74d913`.
The portable builder is `scripts/build_damage_hack_havoc_cohort_r.py`. Its
single `--check` and owned-file formatting completed without numerical or
runtime execution. Support sets retain 28 swords / 22 pistols, 184 registered
first echoes / three unsupported IDs, and 37 sonatas, plus six restricted
teammates / five weapon purposes. Source post-weapon shared-bonus captures,
C3 member counts and same-context sequential coefficient additions are kept,
including the source overestimation caveat. Default / Solo retain formal
assumptions and arbitrary Overrides remain pending. No new public result
shape or original artwork is introduced. Current calculation coverage is
265 / 324 source entries and 282 / 345 ID mappings, with 59 / 63 remaining;
this is not whole-plugin completion. This R / reviewed challenge-history
batch passed its sole library compilation in 1 minute 10 seconds with one
unused import warning; it has no tests, test-target, SQL, numeric, PNG or
live HTTP evidence. Attribution and GPLv3 remain intact.


## S 同奏来源包（代码已接入，数值回归待验证）

`assets/damage/atk-unison-cohort-s-{source,manifest}.json` 与 `scripts/build_damage_atk_unison_cohort_s.py` 固定关联公开提交 `617a28a513ab172a4d7641bfe39675b981d77105`，心 1311 十二条、锁暝 1312 七条完整计划、默认配队及装备接线已落盘。source 为 75,716 字节、SHA-256 `a891d7733b69eb96046340a0b2d85d7c482a899ea31ae14ca9bf69784c8fe14d`，manifest 为 676 字节、SHA-256 `365095e8ea41169550937728c95612a6eba45c205be8a0b5cfbaad8a73a6bf54`；20 个精确公开代码摘要 `886cdb8a1a2f6d67caf01f35f8d643ff1c0508761d61663517eefd12a7f730d0`。唯一 builder `--check` 一致；本轮统一库编译实际一次通过（1 分 03 秒，无警告），没有数值、PNG、双库或业务回归证据。累计代码覆盖为 284 / 324 原入口、301 / 345 映射，余下 40 / 44；这些数字不表示数值验收或整个插件完成。旧来源包保持，归属与 GPLv3 保留。

新增的 `scripts/_legacy_packets.py` 是旧练度 / 挑战离线导出器的私有分包助手，不引入新绘图素材，不加载旧 Python 插件或执行其业务定义。两个导出器与助手本轮只作 AST 语法读取，未执行导出。


## T 生命 / 电漂来源包（实现进展，业务回归待执行）

`assets/damage/life-electro-cohort-t-{source,manifest}.json` 与 `scripts/build_damage_life_electro_cohort_t.py` 固定关联公开提交 `617a28a513ab172a4d7641bfe39675b981d77105`。四个原角色模块共 14 个完整入口、18 个男女映射，真实 20 档技能倍率、78 把主位武器、184 个注册声骸和 37 个合鸣保留。source 为 49,256 字节，SHA-256 `1ac1a8b9f326edf3ec9367baf370ab4faf89ac8d4160e7ee3be0db00201d1631`；manifest 为 700 字节，SHA-256 `98fd04569c9adc3246c98cf0498bb7b9140e395fa052108d8d3fc0707aef88bf`；22 个公开代码摘要 `bb2fc7298bb548c7ace39853a0ba5ff9056d064198a1c97d9532e525bac3a40e`。唯一 `--check` 重建一致，不执行旧插件业务。库编译修复两个可见性错误后通过，后续仅修正一处角色显示名称；没有数值、PNG、SQL、双库或业务回归。T 检查点累计代码覆盖 298 / 324 原入口、319 / 345 映射，余下 26 / 26，不能作为整个插件完成比例。旧来源包、归属与 GPLv3 保留。


## U 霜渐 / 气动来源包（入口代码接入，集中回归待执行）

`assets/damage/glacio-aero-cohort-u-{source,manifest}.json` 与 `scripts/build_damage_glacio_aero_cohort_u.py` 关联固定公开提交 `617a28a513ab172a4d7641bfe39675b981d77105`，仅读取公开 AST，不执行旧插件业务。source 为 93,597 字节，SHA-256 `348ca30be40630cbf4f2ba1f42b22e22d15c4f575ce38c969e572603bed9c0e2`；manifest 为 700 字节，SHA-256 `a36d07ce783c2f045606f7861f80b19f9a693a1a077b30142d84119c66a79c2e`；21 个公开代码摘要 `9ca5f30da886325b6775f0a0678821b8630b804f45a45ea8aa900884f8f759ef`。三位角色完整 26 项，二十档真实倍率、24 长刃 / 28 迅刀 / 22 臂铠、184 个注册声骸 / 3 个拒绝 ID、37 合鸣和八位限定队友用途保留。唯一 builder `--check` 重建一致；库编译一次通过（77.89 秒、无警告），412 个编译输入归档时未变；编译与来源检查不构成数值或业务验收。U 检查点代码覆盖 324 / 324 原入口、345 / 345 映射，整个插件目标仍在进行。没有引入原绘图素材，旧来源包、归属与 GPLv3 保留。


## 极限理论面板公开来源

`assets/panels/theoretical-source-w.json` 包含固定提交 `617a28a513ab172a4d7641bfe39675b981d77105` 的公开 `utils/map/1.json` 原始字节及五条来源摘要，59个原角色、原顺序。归档1,255,427字节，SHA-256 `343424afc02ec91b8e52ff0b0969ca204a54dd0d3c6768094929326880ac3be1`；内层原JSON 1,169,706字节，SHA-256 `2cccabb711111fc11efdb4fbb4f3bee36dee9e4adf8f94e7e1f70aced4f3721f`。来源 digest 为 `061fe84e4fff226949829724886cf34037349511f68ff7ece5cc6538446cc766`。生成器 `scripts/build_panel_theory_source_w.py` 读取固定公开 Git 内容，不导入或执行旧 Python。模板为理论资料，不安装到玩家目录、没有真实UID或用户凭据；运行时 / 数值验收待最终统一回归。

## 面板原版装饰与公开符号 Y

`assets/panel_ui/` 保留固定提交 `617a28a513ab172a4d7641bfe39675b981d77105` 的 56 个面板装饰、7 个元素、37 个合鸣和5个武器类型图片，共105件、3,758,983原始字节。逐文件路径、SHA-256、真实格式和尺寸记在 `manifest.json`；清单56,858字节，SHA-256 `32ec956f9f548d9264f7c4c03233f4109f12b0cbbeb50af06c8137f250ed81ce`。105图片加3个公开代码文件的来源摘要为 `6239d6008e663bedd5691a014b40c220b5709f50f75e1ba9f60649f3a2e50bc4`。武器类型的五个 `.png` 文件实际为 WebP，保留原字节，不重新编码或伪造格式。

构建器 `scripts/build_panel_ui.py` 仅读取固定公开 Git 内容，不执行原业务代码；生成的 Rust includes 引用相同原始字节。运行时按清单摘要版本安装，校验后保留有界缩略图；武器、声骸、技能、共鸣链等动态图片另从管理员维护的公开资源目录读取。归属与 GPLv3 沿原插件保留，本轮没有图片渲染验收。

## AI 世界观知识 Z

`assets/knowledge/lore.json` 从固定提交 `617a28a513ab172a4d7641bfe39675b981d77105` 的五个 `wutheringwaves_ai_rag/data/lore_terms*.json` 合并，沿原排序后项覆盖同名规则，保留346条、73,049原打包字节。SHA-256为 `704bff3716d15591dbbeea788b22e46dcf45768afd89975ab9191cea24cf8c1d`；清单逐项记录五个确切Git路径和原文件摘要。构建器只调用固定 Git show，不执行原 Python 业务、不读取玩家文件。原插件归属及GPLv3保持。

## 公共日历纹理与动态图片 D

`assets/public_calendar_ui/` 归档固定公开提交 `617a28a513ab172a4d7641bfe39675b981d77105` 内层 `wutheringwaves_calendar/texture2d/` 的24件原始纹理，共1,922,477字节，保留原路径对应、真实格式、尺寸及逐文件SHA-256。其中 `matrix.png` 原字节实际是JPEG，扩展名保持原样。纹理包含版本横幅框、标题/分类条、背景、事件底图、角色/武器符号，以及 `tower.png`、`shenhai.png`、`matrix.png` 周期图。

清单SHA-256为 `fee7a102d6434406c7ab7d17c0b2f6c14640b702f933103d17a91185efc97ea0`；24件纹理和四个精确公开消费/模型文件的来源digest为 `7c39820c572459564b071bce21f036ed807c3da196e7821d6c363cc966767f0f`。四个代码路径为 `wutheringwaves_calendar/{draw_calendar_card,calendar_model}.py`、`wutheringwaves_up/{model,pool}.py`。`scripts/build_public_calendar_ui.py` 通过现有固定Git读取助手验证原字节，生成 `src/public_content/artwork_bundled.rs` includes；本轮仅生成一次，没有执行旧Python业务或渲染图片。运行时按确切清单SHA、版本、数量、原字节SHA和尺寸核对，并保留有界缩略图。

`ww日历` 和 `ww卡池倒计时` / 未复刻统计别名的普通查询只读已安装图片，按每图页4张展示，随后保留完整文字和链接；完整报告最多图128页加文128页，图内页脚区分文字与整体页码。原规则周期图不作为实时活动确认。原卡池统计没有使用 `pic`，本次将公开 `pic` 作为额外来源图片展示，不称原版原有统计绘制已复刻。

动态图片只在超级用户主动执行 `ww刷新日历图片`、`ww刷新角色卡池图片`、`ww刷新武器卡池图片` 时下载。允许来源固定为原模型确有示例的 HTTPS 主机 `prod-alicdn-community.kurobbs.com`，不开放任意CDN或签名/凭据参数；不支持来源保留文字。下载客户端沿框架共享HTTP能力和插件任务归属，禁重定向、禁自动重试，不带玩家凭据。每轮单任务、8张、串行且间隔至少一秒，HTTP429停止；每图8 MiB、20秒、4096×4096/64 MiB有界解码，整批四分钟。动态清单最多512来源/1 MiB，引用图片总量128 MiB；内容SHA图片及清单分别原子写入，显式管理时仅清理独立公开缓存中过期SHA文件。详细命令、缺图处理和来源证明见 `docs/PUBLIC_RESOURCES.md`。

原来源归属及GPLv3保持。本轮新增资料只经过固定来源复制、源码审阅和精准格式化，没有HTTP、测试、数据库或PNG验收证据，不声称逐像素复刻。
