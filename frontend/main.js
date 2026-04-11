const API_BASE = 'http://localhost:8000/api';

let allEmails = [];
let currentViewMode = 'category'; // 'category', 'sender', 'subject'
let currentFilter = 'All';
let selectedUids = new Set();

const syncBtn = document.getElementById('sync-btn');
const emailListEl = document.getElementById('email-list');
const filterListEl = document.getElementById('filter-list');
const viewModeSelect = document.getElementById('view-mode');
const loadingEl = document.getElementById('loading');

const bulkBar = document.getElementById('bulk-bar');
const btnMarkRead = document.getElementById('btn-mark-read');
const btnDelete = document.getElementById('btn-delete');
const selectedCountEl = document.getElementById('selected-count');

document.addEventListener('DOMContentLoaded', () => {
  loadEmails();
  
  syncBtn.addEventListener('click', syncEmails);
  
  viewModeSelect.addEventListener('change', (e) => {
    currentViewMode = e.target.value;
    currentFilter = 'All';
    selectedUids.clear();
    updateBulkBar();
    updateFilters();
    renderEmails();
  });
  
  filterListEl.addEventListener('click', (e) => {
    if (e.target.tagName === 'LI') {
      document.querySelectorAll('#filter-list li').forEach(li => li.classList.remove('active'));
      e.target.classList.add('active');
      currentFilter = e.target.getAttribute('data-filter');
      renderEmails();
    }
  });

  // Bulk action handlers
  btnMarkRead.addEventListener('click', () => performBulkAction('mark_read'));
  btnDelete.addEventListener('click', () => performBulkAction('delete'));
});

function getSenderName(senderStr) {
  if (!senderStr) return "Unknown";
  return senderStr.split('<')[0].trim().replace(/"/g, '') || "Unknown";
}

async function loadEmails() {
  try {
    const res = await fetch(`${API_BASE}/emails`);
    const data = await res.json();
    if (data.status === 'success') {
      allEmails = data.data;
      updateFilters();
      renderEmails();
    }
  } catch (err) {
    console.error('Failed to load local emails:', err);
  }
}

async function syncEmails() {
  if (syncBtn.classList.contains('syncing')) {
      try {
          await fetch(`${API_BASE}/sync/stop`, { method: 'POST' });
          resetSyncUI();
      } catch (err) {}
      return;
  }
  
  syncBtn.classList.add('syncing'); 
  syncBtn.classList.add('delete-btn');
  syncBtn.innerHTML = `<span class="sync-icon">⏹</span> Stop Syncing`;
  loadingEl.classList.remove('hidden'); emailListEl.style.opacity = '0.3';
  
  try {
    const res = await fetch(`${API_BASE}/sync`, { method: 'POST' });
    const data = await res.json();
    if (!res.ok && data.status !== 'syncing_already') {
        alert(`Sync failed: ${data.detail}`);
        resetSyncUI();
        return;
    }
    
    // Start polling status since it's a background process now
    pollSyncStatus();
  } catch (err) { 
    alert('Failed to connect to backend server.'); 
    resetSyncUI();
  } 
}

function resetSyncUI() {
    syncBtn.classList.remove('syncing');
    syncBtn.classList.remove('delete-btn');
    syncBtn.innerHTML = `<span class="sync-icon">⟳</span> Sync Emails`;
    loadingEl.classList.add('hidden'); emailListEl.style.opacity = '1';
}

async function pollSyncStatus() {
    try {
        const res = await fetch(`${API_BASE}/sync/status`);
        const data = await res.json();
        
        const titleEl = document.getElementById('progress-title');
        if (titleEl) { // ensures UI isn't broken if element isn't there
            const subEl = document.getElementById('progress-sub');
            const progDl = document.getElementById('prog-download');
            const progAi = document.getElementById('prog-ai');
            
            const statServer = document.getElementById('stat-server');
            const statSaved = document.getElementById('stat-downloaded');
            const statAi = document.getElementById('stat-ai');
            
            let sServer = data.total_server || 0;
            let sSaved = data.total_saved || 0;
            let sAi = data.total_ai || 0;
            
            statServer.textContent = `Server UIDs: ${sServer}`;
            statSaved.textContent = `Downloaded: ${sSaved}`;
            statAi.textContent = `AI Generated: ${sAi}`;
            
            let pctDl = sServer === 0 ? 0 : (sSaved / sServer) * 100;
            let pctAi = sServer === 0 ? 0 : (sAi / sServer) * 100;
            
            progDl.style.width = pctDl + '%';
            progAi.style.width = pctAi + '%';

            if (data.status === "calculating_delta") {
                titleEl.textContent = "Calculating Delta";
                subEl.textContent = "Comparing your local database against Gmail...";
            } else if (data.status === "downloading_bodies") {
                titleEl.textContent = "Downloading Inbox";
                subEl.textContent = "Fetching missing emails over IMAP...";
            } else if (data.status === "processing_ai") {
                titleEl.textContent = "AI Generation Queue";
                subEl.textContent = "Local LLM is crunching summaries...";
            } else {
                titleEl.textContent = "System Syncing";
                subEl.textContent = "Please wait...";
            }
        }

        if (data.is_syncing && data.status !== "completed" && data.status !== "idle" && data.status !== "error") {
            // Force a list reload on our first AI processing tick so the "Pending" items show up instantly!
            if (data.status === "processing_ai" && (data.total_ai === 0 || data.total_ai % 3 === 0)) {
                loadEmails();
            }
            // Add similar progressive render for downloads
            if (data.status === "downloading_bodies" && data.total_saved > 0 && data.total_saved % 50 === 0) {
                loadEmails();
            }
            setTimeout(pollSyncStatus, 2000); // Check again in 2 seconds
        } else {
            // Done completely!
            await loadEmails();
            resetSyncUI();
        }
    } catch (e) {
        console.error("Polling error", e);
        resetSyncUI();
    }
}

async function performBulkAction(action) {
  if (selectedUids.size === 0) return;
  
  const uids = Array.from(selectedUids);
  console.log(`Performing ${action} on ${uids.length} emails`, uids);
  
  try {
    const res = await fetch(`${API_BASE}/bulk`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ action: action, email_uids: uids })
    });
    
    if (res.ok) {
      // Remove from local cache optimistically
      allEmails = allEmails.filter(e => !uids.includes(e.imap_uid));
      selectedUids.clear();
      updateBulkBar();
      updateFilters();
      renderEmails();
    } else {
      const data = await res.json();
      alert(`Bulk action failed: ${data.detail}`);
    }
  } catch (e) {
    alert('Network error attempting bulk action.');
  }
}

function toggleEmailSelection(uid, isChecked) {
  if (isChecked) selectedUids.add(uid);
  else selectedUids.delete(uid);
  updateBulkBar();
}

function updateBulkBar() {
  if (selectedUids.size > 0) {
    bulkBar.classList.remove('hidden');
    selectedCountEl.textContent = `${selectedUids.size} Email${selectedUids.size > 1 ? 's' : ''} Selected`;
  } else {
    bulkBar.classList.add('hidden');
  }
}

function updateFilters() {
  let groups = new Set();
  
  allEmails.forEach(e => {
    if (currentViewMode === 'category') groups.add(e.category || 'Other');
    else if (currentViewMode === 'sender') groups.add(getSenderName(e.sender));
    else if (currentViewMode === 'subject') {
      // Very naive subject clustering (first word)
      const firstWord = (e.subject || 'No Subject').split(' ')[0].replace(/[^a-zA-Z]/g, '');
      groups.add(firstWord || 'Miscellaneous');
    }
  });

  const sortedGroups = Array.from(groups).sort();
  
  filterListEl.innerHTML = `<li class="${currentFilter === 'All' ? 'active' : ''}" data-filter="All">All Items (${allEmails.length})</li>`;
  sortedGroups.forEach(g => {
    const count = allEmails.filter(e => getGroupKey(e) === g).length;
    const isActive = currentFilter === g ? 'active' : '';
    filterListEl.innerHTML += `<li class="${isActive}" data-filter="${escapeHTML(g)}">${escapeHTML(g)} (${count})</li>`;
  });
}

function getGroupKey(email) {
  if (currentViewMode === 'category') return email.category || 'Other';
  if (currentViewMode === 'sender') return getSenderName(email.sender);
  if (currentViewMode === 'subject') return (email.subject || 'No Subject').split(' ')[0].replace(/[^a-zA-Z]/g, '') || 'Miscellaneous';
}

function renderEmails() {
  emailListEl.innerHTML = '';
  
  let emailsToRender = currentFilter === 'All' 
    ? allEmails 
    : allEmails.filter(e => getGroupKey(e) === currentFilter);
    
  if (emailsToRender.length === 0) {
    emailListEl.innerHTML = `<div style="text-align:center;color:var(--text-secondary);padding:50px;">No emails found.</div>`;
    return;
  }
  
  // Group logic within rendering
  const grouped = {};
  emailsToRender.forEach(e => {
    const key = getGroupKey(e);
    if (!grouped[key]) grouped[key] = [];
    grouped[key].push(e);
  });

  Object.entries(grouped).forEach(([groupName, groupEmails]) => {
    // Render group header
    const gHeader = document.createElement('div');
    gHeader.className = 'group-header';
    // Group checkbox
    const allSelectedInGroup = groupEmails.every(e => selectedUids.has(e.imap_uid));
    gHeader.innerHTML = `
      <input type="checkbox" id="gcheck-${escapeHTML(groupName)}" ${allSelectedInGroup ? 'checked' : ''} />
      <h3>${escapeHTML(groupName)} <span style="font-size:0.8rem;color:var(--text-secondary)">(${groupEmails.length})</span></h3>
    `;
    
    // Group check event
    gHeader.querySelector('input').addEventListener('change', (e) => {
      const isChecked = e.target.checked;
      groupEmails.forEach(em => {
        if (em.imap_uid) {
          toggleEmailSelection(em.imap_uid, isChecked);
          const cb = document.getElementById(`cb-${em.imap_uid}`);
          if (cb) cb.checked = isChecked;
        }
      });
    });
    
    emailListEl.appendChild(gHeader);

    // Render cards
    groupEmails.forEach((email) => {
       const uId = email.imap_uid || `temp-${Math.random()}`; // Fallback if old DB is still populated without UID
       const defaultCat = email.category || 'Other';
       const cleanCat = defaultCat.toLowerCase().replace(/[^a-z]/g, '');
       const badgeClass = `badge ${['urgent', 'work', 'personal', 'newsletter'].includes(cleanCat) ? cleanCat : 'other'}`;
       
       const isChecked = selectedUids.has(uId);

       const card = document.createElement('div');
       card.className = `email-card ${isChecked ? 'selected' : ''}`;
       
       card.innerHTML = `
         <div class="check-container">
           <input type="checkbox" id="cb-${uId}" ${isChecked ? 'checked' : ''} />
         </div>
         <div class="email-content">
           <span class="${badgeClass}">${defaultCat}</span>
           <div class="email-header">
             <div class="email-sender">${escapeHTML(getSenderName(email.sender))}</div>
             <div class="email-date">${escapeHTML((email.date || "").substring(0, 22))}</div>
           </div>
           <div class="email-subject">${escapeHTML(email.subject)}</div>
           <div class="email-summary">💡 <strong>AI Summary:</strong> ${escapeHTML(email.summary)}</div>
         </div>
       `;
       
       const cb = card.querySelector('input');
       cb.addEventListener('change', (e) => {
          toggleEmailSelection(uId, e.target.checked);
          if(e.target.checked) card.classList.add('selected');
          else card.classList.remove('selected');
          
          // Re-evaluate group header checkbox
          const gcheck = document.getElementById(`gcheck-${escapeHTML(groupName)}`);
          if (gcheck) gcheck.checked = groupEmails.every(em => selectedUids.has(em.imap_uid));
       });

       emailListEl.appendChild(card);
    });
  });
}

function escapeHTML(str) {
  if (!str) return '';
  return str.replace(/[&<>'"]/g, t => ({ '&':'&amp;', '<':'&lt;', '>':'&gt;', "'":'&#39;', '"':'&quot;' }[t] || t));
}
