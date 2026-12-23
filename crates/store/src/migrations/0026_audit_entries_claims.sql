-- Each Audit's Entries on Claim Evidence, by Audit, so that an Audit's summary counts its claims from them alone
-- (#549). Counted from every Entry of the Audit, a summary read every page of its Entries: the history of a large
-- Source Set read every retained Audit's, and during an Audit, whose writes leave each reader's page cache stale,
-- those reads held the store's reader connections for minutes. A full Audit has no claim, and adds nothing here.
CREATE INDEX audit_entries_claims ON audit_entries (audit_id) WHERE evidence_level = 'claim';
