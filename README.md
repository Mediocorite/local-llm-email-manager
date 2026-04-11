# Local LLM Email Manager 🧠✉️

A completely private, local-first email management application that utilizes open-source LLMs (via Ollama) to automatically summarize, categorize, and deduplicate your chaotic inbox. All data processing occurs securely on your machine—no emails are ever sent to third-party Cloud APIs.

## ✨ Features

- **True Delta-Sync Architecture**: Mathematically calculates the difference between your local cached SQLite inbox and Gmail's server `UIDs`. Only missing emails are fetched over the network, completely mitigating wasted bandwidth.
- **Continuous Background Queue**: Pulls emails dynamically in invisible chunks, immediately injecting UI updates without freezing the browser thread.
- **Local AI Evaluator (`phi3`)**: Evaluates unstructured email bodies to generate structural topic `Categories` and plain-English `Summaries`.
- **Glassmorphic UI Engine**: Responsive, modern, dynamic interface built using Vanilla JS and Vanilla CSS. No clunky frameworks!
- **Bulk Action Capabilities**: Group by *Sender*, *Subject*, or *AI Category*. Check the boxes to seamlessly perform IMAP-verified `Mark as Read` and `Delete` actions simultaneously across hundreds of emails.

## 🚀 Getting Started

### Prerequisites

Ensure you have the following installed on your machine:
- [Python 3.10+](https://www.python.org/downloads/)
- [Node.js](https://nodejs.org/)
- [Ollama](https://ollama.ai/) (Running with the `phi3` model: `ollama run phi3`)

### Environment Settings
Before launching the application, set up your secure Gmail credentials:
1. Navigate to the `backend/` folder.
2. Edit `.env` to include your specific App Password:
```env
GMAIL_USER=your_email@gmail.com
GMAIL_APP_PASSWORD=your_secure_16_digit_app_password
```
*(Never commit `.env` to source control!)*

### One-Click Launch (Windows)

We have provided a streamlined native execution script. 
1. Open PowerShell.
2. Run `./launch.ps1` from the root directory.

The script will automatically handle spinning up the Python `venv`, activating it, verifying background dependencies, and launching both the FastAPI backend and Vite frontend into two detached viewable terminal logging windows.

## 🏗️ Technical Stack
- **Backend Model Setup**: FastAPI + SQLite
- **Artificial Intelligence**: `ollama`, `phi3` architecture
- **Mail Connection**: Native `imaplib` via standard IMAP endpoints
- **Frontend Architecture**: Vite environment running Vanilla HTML5, structural CSS variables, and modern ES6 `fetch` polling.
