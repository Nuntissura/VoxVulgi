CREATE TABLE library_removal_history (
    id INTEGER PRIMARY KEY,
    item_id TEXT NOT NULL,
    title TEXT NOT NULL,
    media_path TEXT NOT NULL,
    removed_at_ms INTEGER,
    delete_method TEXT,
    restored_at_ms INTEGER
);

CREATE INDEX library_removal_history_item
ON library_removal_history(item_id, id DESC);

CREATE TABLE library_removal_history_source (
    removal_id INTEGER NOT NULL REFERENCES library_removal_history(id),
    subscription_id TEXT NOT NULL,
    PRIMARY KEY(subscription_id, removal_id)
);

INSERT INTO library_removal_history(item_id, title, media_path, removed_at_ms, delete_method)
SELECT id, title, media_path,
       CASE WHEN file_status_change_source = 'operator_manual_redownload'
            THEN NULL ELSE file_status_changed_at_ms END,
       file_delete_method
FROM library_item WHERE file_status = 'operator_deleted';

INSERT OR IGNORE INTO library_removal_history_source(removal_id, subscription_id)
SELECT h.id, m.source_subscription_id
FROM library_removal_history h
JOIN media_source_identity i ON i.library_item_id = h.item_id
JOIN media_source_membership m ON m.service = i.service AND m.media_id = i.media_id
WHERE m.source_subscription_id IS NOT NULL;

CREATE TRIGGER library_removal_record
AFTER UPDATE OF file_status ON library_item
WHEN OLD.file_status <> 'operator_deleted' AND NEW.file_status = 'operator_deleted'
BEGIN
    INSERT INTO library_removal_history(item_id, title, media_path, removed_at_ms, delete_method)
    VALUES(NEW.id, NEW.title, NEW.media_path, NEW.file_status_changed_at_ms, NEW.file_delete_method);
    INSERT OR IGNORE INTO library_removal_history_source(removal_id, subscription_id)
    SELECT (SELECT MAX(id) FROM library_removal_history), m.source_subscription_id
    FROM media_source_identity i
    JOIN media_source_membership m ON m.service = i.service AND m.media_id = i.media_id
    WHERE i.library_item_id = NEW.id AND m.source_subscription_id IS NOT NULL;
END;

CREATE TRIGGER library_removal_restore_record
AFTER UPDATE OF file_status ON library_item
WHEN OLD.file_status = 'operator_deleted' AND NEW.file_status = 'available'
BEGIN
    UPDATE library_removal_history SET restored_at_ms = NEW.file_status_changed_at_ms
    WHERE id = (SELECT id FROM library_removal_history WHERE item_id = NEW.id ORDER BY id DESC LIMIT 1);
END;
