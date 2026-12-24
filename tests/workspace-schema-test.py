"""Exact workspace migration SQL only via Python SQLite, not the Rust implementation."""
import pathlib,re,sqlite3,sys
s=pathlib.Path(sys.argv[1]).read_text()
sql=re.search(r'let result=c.execute_batch\("(BEGIN IMMEDIATE;.*?COMMIT;)"\);',s,re.S).group(1)
c=sqlite3.connect(':memory:',isolation_level=None);c.executescript('CREATE TABLE profiles(id TEXT PRIMARY KEY); INSERT INTO profiles VALUES("fixture-existing");')
c.executescript(sql);c.executescript(sql)
assert c.execute('SELECT revision FROM tac_workspace_revision').fetchone()==(0,)
c.execute("INSERT INTO tac_workspace VALUES('generated','generation','Workspace','{}')")
for stmt in ["INSERT INTO tac_workspace VALUES('oversized','generation','Workspace',zeroblob(8193))","UPDATE tac_workspace_revision SET revision=9007199254740992"]:
 try:c.execute(stmt);raise AssertionError('expected SQL rejection')
 except sqlite3.IntegrityError:pass
c.execute('BEGIN IMMEDIATE');c.execute("UPDATE tac_workspace SET name='Changed'");c.execute('ROLLBACK')
assert c.execute('SELECT name FROM tac_workspace').fetchone()==('Workspace',)
assert c.execute('SELECT id FROM profiles').fetchone()==('fixture-existing',)
print('PASS exact workspace SQL schema migration/idempotence/body/revision bound/rollback, unrelated profiles preserved (Python SQLite only)')
