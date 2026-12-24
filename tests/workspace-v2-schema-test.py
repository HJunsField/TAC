"""Actual migration SQL on generated in-memory SQLite, not proof of Rust IPC behavior."""
import pathlib,re,sqlite3,sys
source=pathlib.Path(sys.argv[1]).read_text();sql=re.search(r'let result=c.execute_batch\("(BEGIN IMMEDIATE;.*?COMMIT;)"\);',source,re.S).group(1)
# Simulate old binary schema and existing exact row bytes, then apply migration twice.
legacy=sql.replace(next(line for line in sql.splitlines() if 'CREATE TABLE IF NOT EXISTS tac_workspace_v2' in line),'')
c=sqlite3.connect(':memory:',isolation_level=None);c.executescript(legacy);c.execute("INSERT INTO tac_workspace VALUES('legacy','g1','Legacy','{\"old\":true}')");c.execute('UPDATE tac_workspace_revision SET revision=7');c.executescript(sql);c.executescript(sql)
assert c.execute('SELECT * FROM tac_workspace').fetchall()==[('legacy','g1','Legacy','{"old":true}')];assert c.execute('SELECT revision FROM tac_workspace_revision').fetchone()==(7,)
assert c.execute('SELECT count(*) FROM tac_workspace_v2').fetchone()==(0,)
c.execute("INSERT INTO tac_workspace_v2 VALUES('tree','g2','Tree','{\"new\":true}')");assert c.execute('SELECT count(*) FROM tac_workspace').fetchone()==(1,)
for stmt in ["INSERT INTO tac_workspace_v2 VALUES('bad','g','Bad',zeroblob(8193))","UPDATE tac_workspace_revision SET revision=9007199254740992"]:
 try:c.execute(stmt);raise AssertionError('expected constraint rejection')
 except sqlite3.IntegrityError:pass
# Cross-table replacement and shared revision rollback in one transaction.
c.execute('BEGIN IMMEDIATE');c.execute("DELETE FROM tac_workspace WHERE id='legacy' AND generation='g1'");c.execute("INSERT INTO tac_workspace_v2 VALUES('legacy','g3','Legacy','{\"new\":true}')");c.execute('UPDATE tac_workspace_revision SET revision=8 WHERE revision=7');c.execute('ROLLBACK')
assert c.execute('SELECT id,generation FROM tac_workspace').fetchall()==[('legacy','g1')];assert c.execute('SELECT id,generation FROM tac_workspace_v2').fetchall()==[('tree','g2')];assert c.execute('SELECT revision FROM tac_workspace_revision').fetchone()==(7,)
print('PASS actual v2 migration SQL idempotence, legacy unchanged/old reader isolation, size/revision constraints and cross-table transaction rollback (generated SQLite only)')
