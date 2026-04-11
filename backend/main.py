from fastapi import FastAPI, HTTPException, BackgroundTasks
from fastapi.middleware.cors import CORSMiddleware
from pydantic import BaseModel
from typing import List
from dotenv import load_dotenv
import os

from database import init_db, save_email, get_all_emails, update_email_ai_data, get_all_local_uids, update_sync_state, get_sync_state_db
from email_client import get_all_uids_on_server, get_emails_by_uids, perform_bulk_action
from ai_processor import summarize_and_categorize

load_dotenv()

app = FastAPI(title="Local LLM Email Summarizer API")

app.add_middleware(
    CORSMiddleware,
    allow_origins=["*"],
    allow_credentials=True,
    allow_methods=["*"],
    allow_headers=["*"],
)

GMAIL_USER = os.getenv("GMAIL_USER")
GMAIL_APP_PASSWORD = os.getenv("GMAIL_APP_PASSWORD")

class BulkActionRequest(BaseModel):
    action: str
    email_uids: List[str]

# Global sync state
is_syncing = False

def background_sync_worker(user, password):
    global is_syncing
    is_syncing = True
    
    try:
        update_sync_state(status="calculating_delta")
        print("Fetching all absolute UIDs from server...")
        
        server_uids = get_all_uids_on_server(user, password)
        update_sync_state(total_server=len(server_uids))
        
        if not server_uids:
            update_sync_state(status="completed")
            return
            
        local_uids = get_all_local_uids()
        
        missing_uids = [u for u in server_uids if u not in local_uids]
        print(f"Delta: {len(missing_uids)} missing emails to download.")
        
        chunk_size = 50
        pending_uids_for_ai = []
        
        for i in range(0, len(missing_uids), chunk_size):
            if not is_syncing: break
            update_sync_state(status="downloading_bodies")
            
            chunk = missing_uids[i:i+chunk_size]
            print(f"Downloading chunk {i} to {i+len(chunk)}...")
            
            new_emails = get_emails_by_uids(user, password, chunk)
            
            for em in new_emails:
                save_email(
                    email_id=em['message_id'],
                    imap_uid=em['imap_uid'],
                    subject=em['subject'],
                    sender=em['sender'],
                    date=em['date'],
                    category="Pending",
                    summary="⏳ AI evaluation in progress..."
                )
                pending_uids_for_ai.append(em)
                
            update_sync_state()
            
        update_sync_state(status="processing_ai")
        
        for em in pending_uids_for_ai:
            if not is_syncing:
                print("Sync stopped by user during AI processing.")
                break
                
            print(f"Generating AI for: {em['subject']}")
            cat, summ = summarize_and_categorize(em['body'])
            update_email_ai_data(em['imap_uid'], cat, summ)
            update_sync_state()
            
    except Exception as e:
        print(f"Background Sync Failed: {e}")
        update_sync_state(status="error")
    finally:
        is_syncing = False
        update_sync_state(status="completed")

@app.on_event("startup")
def on_startup():
    init_db()

@app.get("/api/emails")
def get_emails():
    """Retrieve all processed emails from the local database."""
    return {"status": "success", "data": get_all_emails()}

@app.post("/api/sync")
def sync_emails(background_tasks: BackgroundTasks):
    """Start a background process to fetch and process all unseen emails chunk by chunk."""
    if not GMAIL_USER or not GMAIL_APP_PASSWORD:
        raise HTTPException(status_code=400, detail="Gmail credentials missing in .env")
        
    global is_syncing
    if is_syncing:
        return {"status": "syncing_already", "message": "A sync is already running in the background."}
        
    background_tasks.add_task(background_sync_worker, GMAIL_USER, GMAIL_APP_PASSWORD)
    return {"status": "started", "message": "Background sync initiated."}

@app.post("/api/sync/stop")
def stop_sync():
    global is_syncing
    is_syncing = False
    return {"status": "stopped", "message": "Stopping background sync gracefully!"}

@app.get("/api/sync/status")
def get_sync_status():
    """Poll for the background sync status."""
    state = get_sync_state_db()
    state["is_syncing"] = is_syncing
    return state

@app.post("/api/bulk")
def bulk_email_action(req: BulkActionRequest):
    """Perform bulk action on emails by their IMAP UID."""
    if not GMAIL_USER or not GMAIL_APP_PASSWORD:
        raise HTTPException(status_code=400, detail="Gmail credentials missing in .env")
        
    success = perform_bulk_action(GMAIL_USER, GMAIL_APP_PASSWORD, req.email_uids, req.action)
    if success:
        return {"status": "success", "message": f"Action '{req.action}' performed on {len(req.email_uids)} emails."}
    else:
        raise HTTPException(status_code=500, detail="Failed to perform action.")
