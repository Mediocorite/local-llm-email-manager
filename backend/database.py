import sqlite3
import os

DB_PATH = os.path.join(os.path.dirname(__file__), 'emails.db')

def init_db():
    conn = sqlite3.connect(DB_PATH)
    cursor = conn.cursor()
    # We drop for now to restructure the UID schema for the prototype safely
    cursor.execute('DROP TABLE IF EXISTS emails')
    cursor.execute('DROP TABLE IF EXISTS sync_state')
    cursor.execute('''
        CREATE TABLE emails (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            email_id TEXT UNIQUE,
            imap_uid TEXT,
            subject TEXT,
            sender TEXT,
            date TEXT,
            category TEXT,
            summary TEXT
        )
    ''')
    cursor.execute('''
        CREATE TABLE sync_state (
            id INTEGER PRIMARY KEY DEFAULT 1,
            total_server INTEGER DEFAULT 0,
            total_saved INTEGER DEFAULT 0,
            total_ai INTEGER DEFAULT 0,
            status TEXT DEFAULT 'idle'
        )
    ''')
    cursor.execute('''
        INSERT OR IGNORE INTO sync_state (id, total_server, total_saved, total_ai, status) 
        VALUES (1, 0, 0, 0, 'idle')
    ''')
    conn.commit()
    conn.close()

def save_email(email_id, imap_uid, subject, sender, date, category, summary):
    conn = sqlite3.connect(DB_PATH)
    cursor = conn.cursor()
    try:
        cursor.execute('''
            INSERT INTO emails (email_id, imap_uid, subject, sender, date, category, summary)
            VALUES (?, ?, ?, ?, ?, ?, ?)
        ''', (email_id, imap_uid, subject, sender, date, category, summary))
        conn.commit()
    except sqlite3.IntegrityError:
        pass # Already exists
    finally:
        conn.close()

def get_all_emails():
    conn = sqlite3.connect(DB_PATH)
    conn.row_factory = sqlite3.Row
    cursor = conn.cursor()
    cursor.execute('SELECT * FROM emails ORDER BY id DESC')
    rows = cursor.fetchall()
    conn.close()
    return [dict(row) for row in rows]

def update_email_ai_data(imap_uid, category, summary):
    conn = sqlite3.connect(DB_PATH)
    cursor = conn.cursor()
    cursor.execute('''
        UPDATE emails
        SET category = ?, summary = ?
        WHERE imap_uid = ?
    ''', (category, summary, imap_uid))
    conn.commit()
    conn.close()

def email_exists(email_id):
    conn = sqlite3.connect(DB_PATH)
    cursor = conn.cursor()
    cursor.execute('SELECT 1 FROM emails WHERE email_id = ?', (email_id,))
    exists = cursor.fetchone() is not None
    conn.close()
    return exists

def get_all_local_uids():
    conn = sqlite3.connect(DB_PATH)
    cursor = conn.cursor()
    cursor.execute('SELECT imap_uid FROM emails')
    rows = cursor.fetchall()
    conn.close()
    return set(row[0] for row in rows if row[0])

def count_ai_processed():
    conn = sqlite3.connect(DB_PATH)
    cursor = conn.cursor()
    cursor.execute('SELECT COUNT(*) FROM emails WHERE category != "Pending" AND category != "Uncategorized"')
    count = cursor.fetchone()[0]
    conn.close()
    return count

def count_total_saved():
    conn = sqlite3.connect(DB_PATH)
    cursor = conn.cursor()
    cursor.execute('SELECT COUNT(*) FROM emails')
    count = cursor.fetchone()[0]
    conn.close()
    return count

def update_sync_state(total_server=None, status=None):
    conn = sqlite3.connect(DB_PATH)
    cursor = conn.cursor()
    if total_server is not None:
        cursor.execute('UPDATE sync_state SET total_server = ? WHERE id = 1', (total_server,))
    if status is not None:
        cursor.execute('UPDATE sync_state SET status = ? WHERE id = 1', (status,))
        
    saved = count_total_saved()
    ai = count_ai_processed()
    cursor.execute('UPDATE sync_state SET total_saved = ?, total_ai = ? WHERE id = 1', (saved, ai))
    conn.commit()
    conn.close()

def get_sync_state_db():
    conn = sqlite3.connect(DB_PATH)
    conn.row_factory = sqlite3.Row
    cursor = conn.cursor()
    cursor.execute('SELECT * FROM sync_state WHERE id = 1')
    row = cursor.fetchone()
    conn.close()
    return dict(row) if row else {}
