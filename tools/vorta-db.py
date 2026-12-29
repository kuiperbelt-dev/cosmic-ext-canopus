"""A made-up Vorta database for the virtual desktop.

usage: vorta-db.py FOLDER REPOSITORY SCHEMA
  SCHEMA is the file that holds Vorta's tables for the tests."""
import os, re, sqlite3, sys
folder, repo, schema = sys.argv[1], sys.argv[2], sys.argv[3]
os.makedirs(folder, exist_ok=True)
tables = re.search(r'TABLES: &str = r#"(.*?)"#;', open(schema).read(), re.S).group(1)
db = sqlite3.connect(folder + "/settings.db")
db.executescript(tables)
db.executescript(f"""
INSERT INTO schemaversion VALUES (1, 23, '2027-01-01');
INSERT INTO repomodel VALUES (1, '{repo}', '', '2027-01-01', 'repokey-blake2', NULL, NULL, NULL, NULL, '', '');
INSERT INTO backupprofilemodel VALUES (1, 'Home', '2027-01-01', 1, NULL, 'lz4', NULL, NULL, 'interval', 1,
  'hours', 3, 42, 3, 42, 1, 1, 3, 0, 3, 1, 2, 7, 4, 6, 0, NULL, 'x', '', 'notify-send go', '', 1);
INSERT INTO archivemodel VALUES (1, 'a', 'x', 1, datetime('now', 'localtime', '-2 hours'), NULL, NULL);
INSERT INTO sourcedirmodel VALUES (1, '/home/ada/Documents', -1, -1, 1, 1, '2027-01-01');
INSERT INTO repopassword VALUES (1, '{repo}', 'made-up-passphrase');
INSERT INTO settingsmodel VALUES (1, 'use_system_keyring', 0, '', 'x', '', '', 'checkbox');
""")
db.commit()
