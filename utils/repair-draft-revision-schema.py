#!/usr/bin/env python3
"""Reconcile development databases that applied an early, unreleased revision migration.

Normal installations use the current migrations. This preserves existing drafts,
revision identities, graph records, and memberships; it never grants access.
"""
import argparse
import sqlite3


def repair(conn):
    added = []
    definitions = {
        'draft_documents': {
            'approved_revision_id': 'TEXT',
            'published_revision_id': 'TEXT',
        },
        'draft_revision_records': {
            'restored_from_revision_id': 'TEXT REFERENCES draft_revision_records(revision_id)',
        },
    }
    conn.execute('BEGIN IMMEDIATE')
    try:
        for table, columns in definitions.items():
            present = {row[1] for row in conn.execute(f'PRAGMA table_info({table})')}
            if not present:
                raise RuntimeError(f'{table} is missing; run the normal migrations first')
            for column, definition in columns.items():
                if column not in present:
                    conn.execute(f'ALTER TABLE {table} ADD COLUMN {column} {definition}')
                    added.append(f'{table}.{column}')
        if 'draft_documents.approved_revision_id' in added:
            conn.execute('''UPDATE draft_documents SET approved_revision_id = (
                SELECT revision_id FROM draft_revision_records WHERE draft_id=current_draft_id
            ) WHERE current_draft_id IN (SELECT id FROM drafts WHERE status IN ('approved','deployed'))''')
        if 'draft_documents.published_revision_id' in added:
            conn.execute('''UPDATE draft_documents SET published_revision_id=approved_revision_id
                WHERE current_draft_id IN (SELECT id FROM drafts WHERE status='deployed')''')
        conn.commit()
    except BaseException:
        conn.rollback()
        raise
    return added


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--database', required=True, help='Existing local development SQLite file')
    args = parser.parse_args()
    from pathlib import Path
    path = Path(args.database).resolve(strict=True)
    conn = sqlite3.connect(f'file:{path}?mode=rw', uri=True, timeout=15)
    conn.execute('PRAGMA foreign_keys=ON')
    print('Added: ' + ', '.join(repair(conn)))
