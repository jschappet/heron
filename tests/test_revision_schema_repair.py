import importlib.util
from pathlib import Path
import sqlite3
import unittest

spec = importlib.util.spec_from_file_location('repair', Path(__file__).parents[1] / 'utils/repair-draft-revision-schema.py')
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


class RevisionSchemaRepairTests(unittest.TestCase):
    def database(self):
        conn = sqlite3.connect(':memory:')
        conn.execute('PRAGMA foreign_keys=ON')
        conn.executescript('''
            CREATE TABLE drafts(id INTEGER PRIMARY KEY, title TEXT, body_md TEXT, status TEXT);
            CREATE TABLE draft_documents(document_id TEXT PRIMARY KEY,current_draft_id INTEGER);
            CREATE TABLE draft_revision_records(draft_id INTEGER PRIMARY KEY,document_id TEXT,revision_id TEXT UNIQUE,revision_number INTEGER);
            INSERT INTO drafts VALUES(1,'Published work','Keep this','deployed'),(2,'Private work','Keep this too','draft');
            INSERT INTO draft_documents VALUES('a',1),('b',2);
            INSERT INTO draft_revision_records VALUES(1,'a','r1',1),(2,'b','r2',1);
        ''')
        return conn

    def test_repairs_early_schema_without_replacing_documents_or_revisions(self):
        conn = self.database()
        before = conn.execute('SELECT * FROM drafts').fetchall()
        added = module.repair(conn)
        self.assertEqual(len(added), 3)
        self.assertEqual(conn.execute('SELECT * FROM drafts').fetchall(), before)
        self.assertEqual(conn.execute('SELECT revision_id FROM draft_revision_records ORDER BY draft_id').fetchall(), [('r1',), ('r2',)])
        self.assertEqual(conn.execute("SELECT approved_revision_id,published_revision_id FROM draft_documents WHERE document_id='a'").fetchone(), ('r1', 'r1'))
        self.assertEqual(conn.execute("SELECT approved_revision_id,published_revision_id FROM draft_documents WHERE document_id='b'").fetchone(), (None, None))
        self.assertEqual(module.repair(conn), [])

    def test_incomplete_installation_rolls_back_partial_schema_changes(self):
        conn = self.database()
        conn.execute('DROP TABLE draft_revision_records')
        with self.assertRaises(RuntimeError):
            module.repair(conn)
        self.assertNotIn('approved_revision_id', [row[1] for row in conn.execute('PRAGMA table_info(draft_documents)')])


if __name__ == '__main__':
    unittest.main()
