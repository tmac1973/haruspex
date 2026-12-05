/** What an Important emails run stores, as Home's card reads it. */

/** One unread message the model may pick. */
export interface EmailCandidate {
	/** `accountId|messageId`: unique across accounts. */
	id: string;
	accountId: string;
	messageId: string;
	from: string;
	subject: string;
	date: string;
	snippet: string;
}

/** What the card shows for one picked message. */
export interface ImportantEmail {
	id: string;
	why: string;
	source: Omit<EmailCandidate, 'id'>;
}
