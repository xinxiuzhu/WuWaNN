-- 鸣潮插件七表基线结构（SQLite STRICT）；时间列统一使用 Unix 毫秒（INTEGER），零指向 nuono_* 核心表的硬外键。

CREATE TABLE wuwa_bindings (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    owner_user_id INTEGER NOT NULL CHECK (owner_user_id > 0),
    server_id TEXT NOT NULL CHECK (length(server_id) > 0),
    game_uid TEXT NOT NULL CHECK (length(game_uid) > 0),
    is_default INTEGER NOT NULL DEFAULT 0 CHECK (is_default IN (0, 1)),
    is_bound INTEGER NOT NULL DEFAULT 1 CHECK (is_bound IN (0, 1)),
    kuro_account_id TEXT,
    verified INTEGER NOT NULL DEFAULT 0 CHECK (verified IN (0, 1)),
    stamina_threshold INTEGER NOT NULL DEFAULT 235 CHECK (stamina_threshold BETWEEN 0 AND 240),
    stamina_repeat_minutes INTEGER NOT NULL DEFAULT 0 CHECK (stamina_repeat_minutes BETWEEN 0 AND 1440),
    timezone TEXT NOT NULL DEFAULT 'Asia/Shanghai',
    stamina_background_id INTEGER CHECK (stamina_background_id > 0),
    presentation_revision INTEGER NOT NULL DEFAULT 0 CHECK (presentation_revision >= 0),
    gacha_revision INTEGER NOT NULL DEFAULT 0 CHECK (gacha_revision >= 0),
    gacha_next_sequence INTEGER NOT NULL DEFAULT 1 CHECK (gacha_next_sequence > 0),
    panel_revision INTEGER NOT NULL DEFAULT 0 CHECK (panel_revision >= 0),
    panel_roster_revision INTEGER NOT NULL DEFAULT 0 CHECK (panel_roster_revision >= 0),
    panel_account_id TEXT,
    panel_refresh_key TEXT,
    panel_empty_cached_at INTEGER,
    stamina_revision INTEGER NOT NULL DEFAULT 0 CHECK (stamina_revision >= 0),
    stamina_enabled INTEGER NOT NULL DEFAULT 0 CHECK (stamina_enabled IN (0, 1)),
    stamina_next_check_at INTEGER,
    stamina_last_energy INTEGER,
    stamina_episode_key TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (owner_user_id, server_id, game_uid),
    CHECK (kuro_account_id IS NOT NULL OR verified = 0),
    CHECK (is_bound OR (is_default = 0 AND verified = 0 AND kuro_account_id IS NULL AND stamina_enabled = 0)),
    CHECK (server_id != 'unassigned' OR (kuro_account_id IS NULL AND verified = 0))
) STRICT;
CREATE UNIQUE INDEX wuwa_bindings_one_default_per_owner ON wuwa_bindings (owner_user_id) WHERE is_default;

CREATE INDEX wuwa_bindings_stamina_due ON wuwa_bindings (stamina_enabled, stamina_next_check_at, id);
CREATE TABLE wuwa_characters (
    binding_id INTEGER NOT NULL REFERENCES wuwa_bindings(id) ON DELETE CASCADE,
    character_id INTEGER NOT NULL CHECK (character_id > 0),
    role_name TEXT NOT NULL,
    star_level INTEGER NOT NULL CHECK (star_level >= 0),
    attribute_id INTEGER NOT NULL CHECK (attribute_id >= 0),
    attribute_name TEXT,
    weapon_type_id INTEGER NOT NULL CHECK (weapon_type_id >= 0),
    weapon_type_name TEXT,
    roster_revision INTEGER,
    roster_level INTEGER,
    roster_breach INTEGER,
    roster_chain_unlocked INTEGER,
    panel_level INTEGER,
    panel_breach INTEGER,
    chain_unlocked INTEGER,
    weapon_id INTEGER,
    weapon_name TEXT,
    weapon_type INTEGER,
    weapon_star_level INTEGER,
    weapon_level INTEGER,
    weapon_breach INTEGER,
    weapon_reson_level INTEGER,
    skill_normal_lv INTEGER,
    skill_resonance_lv INTEGER,
    skill_circuit_lv INTEGER,
    skill_liberation_lv INTEGER,
    skill_intro_lv INTEGER,
    echo_cost INTEGER,
    panel_revision INTEGER,
    panel_refresh_revision INTEGER,
    panel_schema_version INTEGER,
    panel_rules_version INTEGER,
    panel_resource_version TEXT,
    panel_server_id TEXT,
    panel_source TEXT,
    panel_hash TEXT,
    panel_checked_at INTEGER,
    panel_changed_at INTEGER,
    PRIMARY KEY (binding_id, character_id),
    CHECK ((roster_revision IS NULL AND roster_level IS NULL AND roster_breach IS NULL AND roster_chain_unlocked IS NULL)
        OR (roster_revision IS NOT NULL AND roster_revision >= 0 AND roster_level IS NOT NULL AND roster_level >= 0
            AND (roster_breach IS NULL OR roster_breach >= 0)
            AND (roster_chain_unlocked IS NULL OR roster_chain_unlocked BETWEEN 0 AND 6))),
    CHECK ((panel_revision IS NULL AND panel_refresh_revision IS NULL AND panel_schema_version IS NULL
        AND panel_rules_version IS NULL AND panel_resource_version IS NULL AND panel_server_id IS NULL
        AND panel_source IS NULL AND panel_hash IS NULL AND panel_checked_at IS NULL AND panel_changed_at IS NULL
        AND panel_level IS NULL AND panel_breach IS NULL AND chain_unlocked IS NULL
        AND weapon_id IS NULL AND weapon_name IS NULL AND weapon_type IS NULL
        AND weapon_star_level IS NULL AND weapon_level IS NULL AND weapon_breach IS NULL AND weapon_reson_level IS NULL
        AND skill_normal_lv IS NULL AND skill_resonance_lv IS NULL AND skill_circuit_lv IS NULL
        AND skill_liberation_lv IS NULL AND skill_intro_lv IS NULL AND echo_cost IS NULL)
        OR (panel_revision IS NOT NULL AND panel_revision > 0 AND panel_refresh_revision IS NOT NULL
        AND panel_schema_version IS NOT NULL AND panel_rules_version IS NOT NULL AND panel_resource_version IS NOT NULL
        AND panel_server_id IS NOT NULL AND panel_source IN ('kuro_api', 'pcap', 'card_ocr')
        AND panel_hash IS NOT NULL AND panel_checked_at IS NOT NULL AND panel_changed_at IS NOT NULL
        AND panel_level IS NOT NULL AND panel_level > 0
        AND (panel_breach IS NULL OR panel_breach >= 0)
        AND (chain_unlocked IS NULL OR chain_unlocked BETWEEN 0 AND 6)
        AND weapon_id IS NOT NULL AND weapon_id > 0 AND weapon_name IS NOT NULL
        AND weapon_type IS NOT NULL AND weapon_type >= 0
        AND weapon_star_level IS NOT NULL AND weapon_star_level >= 0
        AND weapon_level IS NOT NULL AND weapon_level >= 0
        AND (weapon_breach IS NULL OR weapon_breach >= 0)
        AND (weapon_reson_level IS NULL OR weapon_reson_level >= 0)
        AND (skill_normal_lv IS NULL OR skill_normal_lv BETWEEN 0 AND 20)
        AND (skill_resonance_lv IS NULL OR skill_resonance_lv BETWEEN 0 AND 20)
        AND (skill_circuit_lv IS NULL OR skill_circuit_lv BETWEEN 0 AND 20)
        AND (skill_liberation_lv IS NULL OR skill_liberation_lv BETWEEN 0 AND 20)
        AND (skill_intro_lv IS NULL OR skill_intro_lv BETWEEN 0 AND 20)
        AND (echo_cost IS NULL OR echo_cost >= 0))),
    CHECK (roster_revision IS NOT NULL OR panel_revision IS NOT NULL)
) STRICT;
CREATE INDEX wuwa_characters_roster ON wuwa_characters(binding_id, roster_revision, roster_level, character_id);
CREATE INDEX wuwa_characters_hold ON wuwa_characters(character_id, chain_unlocked, binding_id);
CREATE INDEX wuwa_characters_weapon ON wuwa_characters(weapon_id, binding_id);

CREATE TABLE wuwa_character_echoes (
    binding_id INTEGER NOT NULL,
    character_id INTEGER NOT NULL CHECK (character_id > 0),
    slot INTEGER NOT NULL CHECK (slot BETWEEN 0 AND 4),
    phantom_prop_id INTEGER NOT NULL CHECK (phantom_prop_id >= 0),
    phantom_id INTEGER NOT NULL CHECK (phantom_id >= 0),
    echo_name TEXT NOT NULL,
    echo_cost INTEGER NOT NULL CHECK (echo_cost >= 0),
    echo_quality INTEGER NOT NULL CHECK (echo_quality >= 0),
    echo_level INTEGER NOT NULL CHECK (echo_level >= 0),
    fetter_group_id INTEGER NOT NULL CHECK (fetter_group_id >= 0),
    fetter_name TEXT NOT NULL,
    fetter_num INTEGER NOT NULL CHECK (fetter_num >= 0),
    main1_name TEXT,
    main1_value TEXT,
    main2_name TEXT,
    main2_value TEXT,
    sub1_name TEXT,
    sub1_value TEXT,
    sub2_name TEXT,
    sub2_value TEXT,
    sub3_name TEXT,
    sub3_value TEXT,
    sub4_name TEXT,
    sub4_value TEXT,
    sub5_name TEXT,
    sub5_value TEXT,
    PRIMARY KEY (binding_id, character_id, slot),
    FOREIGN KEY (binding_id, character_id) REFERENCES wuwa_characters(binding_id, character_id) ON DELETE CASCADE,
    CHECK ((main1_name IS NULL) = (main1_value IS NULL)),
    CHECK ((main2_name IS NULL) = (main2_value IS NULL)),
    CHECK ((sub1_name IS NULL) = (sub1_value IS NULL)),
    CHECK ((sub2_name IS NULL) = (sub2_value IS NULL)),
    CHECK ((sub3_name IS NULL) = (sub3_value IS NULL)),
    CHECK ((sub4_name IS NULL) = (sub4_value IS NULL)),
    CHECK ((sub5_name IS NULL) = (sub5_value IS NULL))
) STRICT;
CREATE INDEX wuwa_character_echoes_fetter ON wuwa_character_echoes(fetter_group_id, binding_id);
CREATE INDEX wuwa_character_echoes_phantom ON wuwa_character_echoes(phantom_id, binding_id);
CREATE TABLE wuwa_gacha_records (
    id TEXT PRIMARY KEY,
    binding_id INTEGER NOT NULL REFERENCES wuwa_bindings(id),
    sequence INTEGER NOT NULL CHECK (sequence > 0),
    pool_id INTEGER NOT NULL CHECK (pool_id BETWEEN 1 AND 13),
    position INTEGER NOT NULL CHECK (position >= 0),
    resource_id INTEGER NOT NULL CHECK (resource_id >= 0),
    quality_level INTEGER NOT NULL CHECK (quality_level BETWEEN 3 AND 5),
    resource_type TEXT NOT NULL CHECK (resource_type IN ('角色', '武器')),
    name TEXT NOT NULL CHECK (length(name) > 0),
    item_count INTEGER NOT NULL DEFAULT 1 CHECK (item_count BETWEEN 1 AND 1000000),
    pulled_at TEXT NOT NULL CHECK (length(pulled_at) = 19),
    timezone_offset_minutes INTEGER CHECK (timezone_offset_minutes IS NULL OR timezone_offset_minutes BETWEEN -840 AND 840),
    external_id TEXT,
    id_namespace TEXT,
    gacha_id TEXT,
    source TEXT NOT NULL CHECK (length(source) > 0),
    source_order INTEGER NOT NULL DEFAULT 0 CHECK (source_order >= 0),
    extra_json TEXT NOT NULL DEFAULT '{}',
    origin_json TEXT,
    deleted INTEGER NOT NULL DEFAULT 0 CHECK (deleted IN (0, 1)),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (binding_id, sequence),
    CHECK ((external_id IS NULL) = (id_namespace IS NULL))
) STRICT;
CREATE INDEX wuwa_gacha_records_pool ON wuwa_gacha_records(binding_id, pool_id, position, sequence);
CREATE INDEX wuwa_gacha_records_pity ON wuwa_gacha_records(binding_id, pool_id, deleted, quality_level, position, sequence);
CREATE INDEX wuwa_gacha_records_time ON wuwa_gacha_records(binding_id, pool_id, pulled_at, position);
CREATE UNIQUE INDEX wuwa_gacha_records_external ON wuwa_gacha_records(binding_id, id_namespace, external_id) WHERE external_id IS NOT NULL;
CREATE TABLE wuwa_rankings (
 id INTEGER PRIMARY KEY AUTOINCREMENT,
 binding_id INTEGER NOT NULL REFERENCES wuwa_bindings(id) ON DELETE CASCADE,
 kind TEXT COLLATE BINARY NOT NULL CHECK (kind IN ('training','endless','matrix')),
 period TEXT COLLATE BINARY NOT NULL,
 region INTEGER NOT NULL CHECK (region >= 0 AND region <= 4294967295),
 record_key TEXT COLLATE BINARY NOT NULL,
 revision INTEGER NOT NULL CHECK (revision > 0),
 score REAL, score_text TEXT COLLATE BINARY,
 observed_at INTEGER, submitted_at INTEGER,
 source_kind TEXT COLLATE BINARY NOT NULL CHECK(source_kind = 'current'),
 content_digest TEXT COLLATE BINARY NOT NULL CHECK(length(content_digest)=64),
 detail_json TEXT NOT NULL CHECK(length(detail_json)<=8388608),
 CHECK(score_text IS NULL OR length(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(score_text,'0',''),'1',''),'2',''),'3',''),'4',''),'5',''),'6',''),'7',''),'8',''),'9',''))=0),
 CHECK ((kind='training' AND score IS NOT NULL AND score>=0 AND score<=1000000000000000 AND score_text IS NULL AND period='' AND region=0 AND record_key='training') OR (((kind='endless' AND region=12) OR (kind='matrix' AND region=1)) AND score IS NULL AND score_text IS NOT NULL AND length(score_text)=20 AND score_text>='00000000000000000000' AND score_text<='18446744073709551615')),
 CHECK (submitted_at IS NOT NULL AND (kind='training' OR observed_at IS NOT NULL)),
 UNIQUE(binding_id,kind,record_key)
) STRICT;
CREATE TABLE wuwa_group_members (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    group_id INTEGER NOT NULL CHECK (group_id > 0),
    binding_id INTEGER NOT NULL REFERENCES wuwa_bindings(id) ON DELETE CASCADE,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    revision INTEGER NOT NULL DEFAULT 1 CHECK (revision >= 0),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (group_id, binding_id)
) STRICT;
CREATE INDEX wuwa_group_members_binding ON wuwa_group_members(binding_id);

CREATE TABLE wuwa_artworks (
    id TEXT NOT NULL PRIMARY KEY,
    kind TEXT NOT NULL,
    character_id INTEGER NOT NULL,
    blob_sha256 TEXT NOT NULL,
    bytes INTEGER NOT NULL CHECK (bytes BETWEEN 1 AND 8388608),
    width INTEGER NOT NULL CHECK (width BETWEEN 1 AND 4096),
    height INTEGER NOT NULL CHECK (height BETWEEN 1 AND 4096),
    media_type TEXT NOT NULL CHECK (media_type IN ('image/png','image/jpeg','image/webp')),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0),
    actor TEXT,
    aliases_json TEXT NOT NULL DEFAULT '[]',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;
CREATE INDEX wuwa_artworks_gallery ON wuwa_artworks(kind, character_id, enabled, id);
CREATE INDEX wuwa_artworks_global ON wuwa_artworks(kind, enabled, id);
