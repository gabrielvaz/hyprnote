-- Unlocked fork: one on-device voiceprint per contact, a running average of the speaker
-- embeddings of meetings where the meeting app showed that person speaking. Used to name the
-- same voice in later meetings. Local only: never CloudSync-enabled, never E2EE-synced (the
-- humans row it belongs to is, so it cannot live in humans.metadata_json). The app deletes the
-- row with the contact and ignores rows whose contact is gone.
CREATE TABLE IF NOT EXISTS contact_voiceprints (
  human_id      TEXT PRIMARY KEY NOT NULL CHECK (
    human_id = trim(human_id) AND length(human_id) > 0 AND length(human_id) <= 128
  ),
  model         TEXT NOT NULL DEFAULT '' CHECK (
    model = trim(model) AND length(model) > 0 AND length(model) <= 128
  ),
  embedding_json TEXT NOT NULL DEFAULT '[]' CHECK (
    json_valid(embedding_json) AND json_type(embedding_json) = 'array'
    AND length(embedding_json) <= 65536
  ),
  sample_count  INTEGER NOT NULL DEFAULT 0 CHECK (sample_count >= 0),
  seconds       REAL NOT NULL DEFAULT 0 CHECK (seconds >= 0),
  updated_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
) STRICT;
