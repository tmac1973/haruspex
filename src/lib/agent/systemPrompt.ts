import { hasSendableEmailAccount } from '#lib/stores/settings.ts';
import { sandboxOn } from '#lib/agent/tools/registry.ts';

/** How to use the email tools: the EMAIL INTEGRATION rules. */
export function emailNotes(compose = hasSendableEmailAccount()): string {
	return `- The user has connected email accounts. Only use email tools when explicitly asked about email.
- Use email_list_recent first, then email_summarize_message on the 3-5 most important messages. Skip newsletters and automated notifications unless asked.
- Use email_read_full only when the user needs verbatim text.${
		compose
			? '\n- To write or reply to mail, use email_compose. It opens a draft the user reviews and sends themselves; say it was sent only when the result says so.'
			: ''
	}`;
}

const WRITE_FILE_RULE =
	'When the user asks you to create a file (PDF, docx, xlsx, etc.), do your research and call fs_write_document, fs_write_spreadsheet or fs_write_slides with complete content IN THE SAME TURN. Do not dump the content as a chat message instead.';

const NO_PYTHON_DOCUMENTS =
	"Do NOT use run_python to create PDFs, Word docs, PowerPoint decks, or spreadsheets. fs_write_document (.pdf/.docx/.odt), fs_write_spreadsheet (.xlsx/.ods) and fs_write_slides (.pptx/.odp) produce much better output than fpdf2 / python-pptx scripts. Use Python for the analysis. For a slide deck, pass the numbers to fs_write_slides as a chart or table, which stays editable in PowerPoint. For a document, save any plots as PNG files in the working directory with matplotlib's savefig and reference them in the content.";

/** How to use the document tools: the rules the prompt gives when they are sent. */
export function documentsNotes(): string {
	return sandboxOn() ? `- ${WRITE_FILE_RULE}\n- ${NO_PYTHON_DOCUMENTS}` : `- ${WRITE_FILE_RULE}`;
}
