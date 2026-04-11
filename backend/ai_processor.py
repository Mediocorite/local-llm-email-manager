import ollama
import json

# Standard Llama 3 (8b) or Phi-3 can be used. We default to phi3 to easily accommodate 4GB VRAM.
OLLAMA_MODEL = "phi3"

def summarize_and_categorize(email_text):
    prompt = f"""
    You are an AI assistant that reads emails and provides a short summary and category.
    Read the following email text and respond strictly in JSON format with two keys: "category" and "summary".
    The category must be one of: "Newsletter", "Work", "Urgent", "Personal", "Other".
    The summary must be 1 to 3 short sentences.
    
    Email Text:
    {email_text}
    """
    
    try:
        response = ollama.chat(model=OLLAMA_MODEL, messages=[
            {
                'role': 'user',
                'content': prompt
            }
        ], format='json')
        
        result = json.loads(response['message']['content'])
        return result.get('category', 'Other'), result.get('summary', 'No summary generated.')
    except Exception as e:
        print(f"Error calling Ollama: {e}")
        return "Unknown", "Error processing with AI."
