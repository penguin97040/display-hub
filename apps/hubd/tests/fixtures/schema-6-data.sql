-- Representative data in the layout schema 6 used, for the upgrade tests: what schema 5 had (a paired helper,
-- `dhc_test_helper`, and a revoked one, a helper invite not yet used, `invite-before-upgrade`, an admin
-- pairing code not yet used, `pair-before-upgrade`, and pages of each source, one of them made from a
-- template with its settings), plus a second display, a list page made from a template without settings, a
-- setup code for a display not yet used (`enrol-before-upgrade`), a publisher (`dhp_test_maker`), and
-- Display firmware: two packages, the maker's name, and an offer that was installed, one called off and
-- one still open. The admin's token is `dha_test_admin` and the first display's `dhd_test_desk`.
INSERT INTO pages (id, title, kind, source, feed, position, stale_after_seconds, created_at,
                   quality, updated_at, data, note, stored_at, template, settings) VALUES
    ('pi-status', 'Pi status', 'big_number', 'helper', 'pi-status', 0, 1800, 100,
     'provider_reported', 1794340200,
     '{"value":48.2,"decimals":1,"unit":"°C","caption":"CPU temperature"}', NULL, 1794340200,
     'pi-status/1', '{"sensor":"cpu"}'),
    ('words', 'Words', 'text', 'manual', NULL, 1, 86400, 101,
     'manual', 1794333600, '{"text":"Back at 3 pm"}', 'Typed in at lunch', 1794333600, NULL, NULL),
    ('chatgpt-plus', 'ChatGPT Plus', 'meter', 'demo', 'chatgpt-plus', 2, 3600, 102,
     'demo', 1794340000,
     '{"items":[{"id":"five-hour","label":"Five-hour allowance used","percent":63.0},{"id":"weekly","label":"Weekly allowance used","percent":38.0}]}',
     'Sample figures, not real usage', 1794340000, NULL, NULL),
    ('flights', 'Flights', 'nearby-flights/1', 'helper', 'flights', 3, 1800, 103,
     NULL, NULL, NULL, NULL, NULL, NULL, NULL),
    ('shopping', 'Shopping', 'list', 'manual', NULL, 4, 86400, 104,
     'manual', 1794330000, '{"items":[{"text":"Milk"},{"text":"Bread","detail":"two"}]}', NULL, 1794330000,
     'list/1', NULL);
INSERT INTO devices (id, name, enrolled_at, last_seen_at, info, revoked_at, auto_update) VALUES
    ('d-desk', 'Desk', 200, 1794340000,
     '{"device_type":"llm-usage-display","firmware_version":"0.1.1","hardware_revision":"waveshare-amoled-1.8-v2","protocol_version":1}',
     NULL, 0),
    ('d-kitchen', 'Kitchen', 220, 1794300000,
     '{"device_type":"llm-usage-display","firmware_version":"0.1.0","hardware_revision":"waveshare-amoled-1.8-v2","protocol_version":1}',
     NULL, 0),
    ('d-old', 'Old desk', 150, 160, NULL, 170, 0);
INSERT INTO display_pages (device_id, page_id) VALUES
    ('d-desk', 'pi-status'), ('d-desk', 'words'), ('d-desk', 'flights'), ('d-kitchen', 'shopping');
INSERT INTO credentials (token_hash, role, subject, label, created_at, revoked_at) VALUES
    (x'2392934921664530d050386a18aa43986e24293efde8aed9f90671262da5955e', 'admin', 'a-1', 'Study computer', 90, NULL),
    (x'922975bcc4a6366f709c88c0facf95edccb6c277bb997be14e007bdee2356213', 'device', 'd-desk', 'Desk', 200, NULL),
    (x'77aaa9dc03f9d13654f090f027629275afb77c54b4536aa84e4b7fa35f9c7439', 'helper', 'h-pi', 'Pi status', 210, NULL),
    (x'3e6968da03610987b408dfd0e555d9cfd4ccdbf88450961eee913704bf33dac5', 'publisher', 'p-1', 'Maker', 220, NULL),
    (x'05', 'helper', 'h-old', 'Old laptop', 300, 310);
INSERT INTO one_time_codes (code_hash, purpose, label, created_at, expires_at, used_at) VALUES
    (x'10', 'device-enrol', 'Desk', 190, 790, 200),
    (x'79bf5407764f897b0ca641d76ca2c4a3313bb36b9a04892e38f9fce9ee675210', 'helper-pair',
     '{"label":"Laptop","feeds":["flights"]}', 1794340740, 1794341400, NULL),
    (x'6a45e965d8aabaf32b3c97f4399f80a18cf4aed3f7841cdd6f636734488987a2', 'admin-pair', 'Second computer', 1794340740, 1794341400, NULL),
    (x'869a6ef725f16887e0679478f8d1199c605c0038b9a6a6a97755a3da7fb2b949', 'device-enrol', 'Hall', 1794340740, 1794341400, NULL);
INSERT INTO helper_feeds (subject, feed) VALUES
    ('h-pi', 'pi-status'), ('h-pi', 'claude-max'), ('h-old', 'flights');
INSERT INTO audit_log (at, event, detail) VALUES (210, 'helper_paired', 'h-pi (Pi status)');
INSERT INTO firmware_packages (id, device_type, hardware_revisions, firmware_version, security_counter, summary,
                               signer_key_id, signer_public_key, image_size, size, update_size, usb_install,
                               key_set, uploaded_at, uploaded_by_role, uploaded_by) VALUES
    ('f-old', 'llm-usage-display', '["waveshare-amoled-1.8-v2"]', '0.1.0', 1, NULL, 'a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1', '0400000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000',
     100, 300, 280, 1, NULL, 1794000000, 'admin', 'a-1'),
    ('f-new', 'llm-usage-display', '["waveshare-amoled-1.8-v2"]', '0.1.1', 1, 'Small fixes', 'a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1', '0400000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000',
     100, 300, 280, 1, '["a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1"]', 1794100000, 'publisher', 'p-1');
INSERT INTO firmware_signers (key_id, label, updated_at) VALUES
    ('a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1', 'Maker', 1794000100);
INSERT INTO firmware_offers (id, device_id, package_id, firmware_version, from_version, made_at, made_by,
                             expires_at, state, reason, reported_version, updated_at, ended_at) VALUES
    ('o-done', 'd-desk', 'f-new', '0.1.1', '0.1.0', 1794200000, 'a-1', 1794286400, 'installed', NULL, '0.1.1',
     1794200600, 1794200600),
    ('o-called-off', 'd-kitchen', 'f-old', '0.1.0', NULL, 1794000200, 'a-1', 1794086600, 'cancelled', NULL, NULL,
     1794000300, 1794000300),
    ('o-open', 'd-kitchen', 'f-new', '0.1.1', '0.1.0', 1794340000, 'a-1', 1794426400, 'offered', NULL, NULL,
     1794340000, NULL);
