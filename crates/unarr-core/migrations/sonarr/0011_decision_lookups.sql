-- What every release of a search, an RSS sync or a push looks up while it
-- is decided on (issue #143): the scene mappings by the cleaned title the
-- parser found, and the series' blocklist. Without an index each lookup
-- read the whole table, some 16,000 scene mappings, several times a
-- release.
CREATE INDEX scene_mappings_parse_term ON scene_mappings(parse_term);
CREATE INDEX blocklist_series ON blocklist(series_id);
