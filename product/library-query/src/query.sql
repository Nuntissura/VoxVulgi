identity_text_matches AS MATERIALIZED (
 -- Literal substring search scans whole fields; avoid a UNION merge plan walking a non-covering key index.
 SELECT service,media_id FROM media_source_identity i NOT INDEXED WHERE {identity}
 UNION
 SELECT service,media_id FROM media_title_override o NOT INDEXED WHERE {override}
 UNION
 SELECT service,media_id FROM media_provider_metadata m NOT INDEXED WHERE {metadata}
 UNION
 SELECT service,media_id FROM media_source_membership s NOT INDEXED WHERE {membership}
), text_matches AS MATERIALIZED (
 SELECT li.id FROM library_item li NOT INDEXED
 WHERE {item}
 UNION
 SELECT i.library_item_id FROM identity_text_matches hits
 CROSS JOIN media_source_identity i ON i.service=hits.service AND i.media_id=hits.media_id
 JOIN library_item li ON li.id=i.library_item_id
 UNION SELECT it.item_id FROM library_item_tag it JOIN tag t ON t.id=it.tag_id WHERE {tag}
 UNION SELECT it.item_id FROM library_item_smart_tag it JOIN smart_tag t ON t.id=it.smart_tag_id WHERE {smart_tag}
)
