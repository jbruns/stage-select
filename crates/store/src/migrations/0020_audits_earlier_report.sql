-- An Entry's ROMs list only what it Counts Towards, and the report is stage-select.audit/2 (ADR 0017's amendment of
-- 2026-12-07, #499). Each Audit recorded before this is kept as it was and marked as recorded under the earlier
-- report, stage-select.audit/1, whose Entries listed every ROM their payload matched: its Source Set is Stale until
-- audited again, nothing is planned from it, and its report and Entries are no longer served.
ALTER TABLE audits ADD COLUMN earlier_report INTEGER NOT NULL DEFAULT 0;
UPDATE audits SET earlier_report = 1;

-- A ROM Available Elsewhere names the first Game holding it, in DAT order, and how many others do, where it named
-- every one of them: the same Games, so that a Game's Available Elsewhere reads alike whichever Audit recorded it.
UPDATE audit_games SET available_elsewhere = (
    SELECT json_group_array(
        CASE WHEN json_array_length(e.value, '$.games') > 1
             THEN json_object('rom', json_extract(e.value, '$.rom'),
                              'game', json_extract(e.value, '$.games[0]'),
                              'other_games', json_array_length(e.value, '$.games') - 1)
             ELSE json_object('rom', json_extract(e.value, '$.rom'),
                              'game', json_extract(e.value, '$.games[0]'))
        END)
    FROM json_each(audit_games.available_elsewhere) e
)
WHERE available_elsewhere IS NOT NULL AND available_elsewhere <> '[]';

-- An Audit's content SHA-256 no longer counts the ROMs each Entry lists, which an earlier Audit lists in full and a
-- later one narrowed: an Audit after this of an unchanged Source Set finds what the earlier one did. Each finished
-- Audit's is forgotten, and the store records it again from its rows when it opens.
UPDATE audits SET content_sha256 = NULL WHERE status = 'finished' AND pruned_at IS NULL;
