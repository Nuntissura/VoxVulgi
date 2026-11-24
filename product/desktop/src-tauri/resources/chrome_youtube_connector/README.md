# VoxVulgi YouTube connector

1. In VoxVulgi Options → Video Archiver → YouTube sign-in, export the connector folder.
2. In the Chrome profile used for YouTube, open `chrome://extensions`, enable Developer mode, choose **Load unpacked**, and select that folder.
3. Sign into YouTube in that profile. Open this connector from Chrome's Extensions menu and choose **Export YouTube session**.
4. In VoxVulgi choose **Choose Chrome session export…**, select the downloaded JSON, and choose **Save and test Chrome session**. Choosing a file only stages a draft. Saving explicitly replaces the saved credential source.
5. A successful YouTube test confirms the session. Keep the export private; remove its downloaded copy after import. Repeat export/import if YouTube expires the session.

Chrome remains open. Firefox's direct browser connection is unchanged. This extension reads only this profile's unpartitioned YouTube cookies after a button click. It has no background worker, content script, network receiver, persistent storage, cookie-write action, or automatic sync. It cannot silently install itself. Private/incognito profiles are unsupported. A policy-managed Chrome installation may forbid unpacked extensions; use an approved YouTube-only cookie export with the same import flow instead.
