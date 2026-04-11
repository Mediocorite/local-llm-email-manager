import imaplib
import email
from email.header import decode_header
from bs4 import BeautifulSoup
import os
from database import email_exists

def clean_html(raw_html):
    soup = BeautifulSoup(raw_html, "html.parser")
    return soup.get_text(separator=" ", strip=True)

def get_all_uids_on_server(user, password):
    try:
        mail = imaplib.IMAP4_SSL("imap.gmail.com")
        mail.login(user, password)
        mail.select("inbox")
        status, messages = mail.uid('SEARCH', None, 'ALL')
        email_uids = messages[0].split()
        mail.logout()
        return [uid.decode('utf-8') for uid in email_uids]
    except Exception as e:
        print(f"UID Fetch Error: {e}")
        return []

def get_emails_by_uids(user, password, target_uids):
    try:
        mail = imaplib.IMAP4_SSL("imap.gmail.com")
        mail.login(user, password)
        mail.select("inbox")
        
        results = []
        for u_id in target_uids:
            status, msg_data = mail.uid('FETCH', u_id, "(RFC822)")
            for response_part in msg_data:
                if isinstance(response_part, tuple):
                    msg = email.message_from_bytes(response_part[1])
                    
                    message_id = msg.get("Message-ID", str(u_id))
                    
                    subject, encoding = decode_header(msg.get("Subject", ""))[0]
                    if isinstance(subject, bytes):
                        subject = subject.decode(encoding if encoding else "utf-8", errors="ignore")
                        
                    sender = msg.get("From", "")
                    date = msg.get("Date", "")
                    
                    body = ""
                    if msg.is_multipart():
                        for part in msg.walk():
                            content_type = part.get_content_type()
                            content_disposition = str(part.get("Content-Disposition"))
                            
                            if content_type == "text/plain" and "attachment" not in content_disposition:
                                body = part.get_payload(decode=True).decode("utf-8", errors="ignore")
                                break
                            elif content_type == "text/html" and "attachment" not in content_disposition:
                                html_body = part.get_payload(decode=True).decode("utf-8", errors="ignore")
                                body = clean_html(html_body)
                                break
                    else:
                        payload = msg.get_payload(decode=True)
                        if payload:
                            body = payload.decode("utf-8", errors="ignore")
                            if msg.get_content_type() == "text/html":
                                body = clean_html(body)
                    
                    results.append({
                        "message_id": message_id,
                        "imap_uid": str(u_id),
                        "subject": str(subject),
                        "sender": str(sender),
                        "date": str(date),
                        "body": body[:2000]
                    })
        mail.logout()
        return results
    except Exception as e:
        print(f"IMAP Error: {e}")
        return []

def perform_bulk_action(user, password, uids, action):
    try:
        mail = imaplib.IMAP4_SSL("imap.gmail.com")
        mail.login(user, password)
        mail.select("inbox")
        
        # uids is a list of string IMAP UIDs
        uid_str = ",".join(uids)
        if not uid_str:
            return True
            
        if action == "mark_read":
            mail.uid('STORE', uid_str, '+FLAGS', '\\Seen')
        elif action == "delete":
            mail.uid('STORE', uid_str, '+FLAGS', '\\Deleted')
            mail.expunge() # actually remove them
            
        mail.logout()
        return True
    except Exception as e:
        print(f"Bulk action error: {e}")
        return False
