import { describe, it, expect, vi, beforeEach } from 'vitest';

const secrets = await vi.hoisted(async () =>
	(await import('#lib/testing/invoke.ts')).fakeSecretStore()
);

const { unexpectedInvoke } = await vi.hoisted(() => import('#lib/testing/invoke.ts'));

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore(secrets.routes, unexpectedInvoke)
);

import { getSettings, setEmailAccounts, type EmailAccount } from './settings';
import { forgetEmailPassword, migrateEmailSecrets, withStoredEmailPassword } from './emailSecrets';

function account(over: Partial<EmailAccount> = {}): EmailAccount {
	return {
		id: 'a1',
		label: 'Work',
		enabled: true,
		sendEnabled: false,
		provider: 'custom',
		emailAddress: 'me@example.com',
		password: 'inline-pw',
		imapHost: 'imap.example.com',
		imapPort: 993,
		imapTls: 'implicit',
		smtpHost: '',
		smtpPort: 0,
		smtpTls: 'implicit',
		...over
	};
}

beforeEach(() => {
	secrets.reset();
	setEmailAccounts([]);
});

describe('migrateEmailSecrets', () => {
	it('moves an inline password into the keychain and keeps a reference', async () => {
		setEmailAccounts([account()]);
		await migrateEmailSecrets();
		expect(secrets.stored.get('email:a1')).toBe('inline-pw');
		expect(getSettings().integrations.email.accounts[0]).toMatchObject({
			password: '',
			passwordRef: 'email:a1'
		});
	});

	it('leaves the inline password intact when the secret store refuses the write', async () => {
		vi.spyOn(console, 'warn').mockImplementation(() => {});
		secrets.refuseSet = true;
		setEmailAccounts([account()]);
		await migrateEmailSecrets();
		expect(secrets.stored.size).toBe(0);
		expect(getSettings().integrations.email.accounts[0].password).toBe('inline-pw');
	});

	it('skips migration when no lasting secret store is available', async () => {
		secrets.available = false;
		setEmailAccounts([account()]);
		await migrateEmailSecrets();
		expect(secrets.stored.size).toBe(0);
		expect(getSettings().integrations.email.accounts[0].password).toBe('inline-pw');
	});
});

describe('saving and deleting', () => {
	it('stores a reference and an empty password where there is a keychain', async () => {
		const saved = await withStoredEmailPassword(account({ password: '' }), 'new-pw');
		expect(secrets.stored.get('email:a1')).toBe('new-pw');
		expect(saved).toMatchObject({ password: '', passwordRef: 'email:a1' });
	});

	it('rejects when saving to the secret store fails', async () => {
		secrets.refuseSet = true;
		await expect(withStoredEmailPassword(account({ password: '' }), 'new-pw')).rejects.toThrow();
	});

	it('deletes the kept password, and never throws doing it', async () => {
		secrets.stored.set('email:a1', 'pw');
		await forgetEmailPassword(account({ password: '', passwordRef: 'email:a1' }));
		expect(secrets.stored.has('email:a1')).toBe(false);

		secrets.refuseDelete = true;
		await expect(
			forgetEmailPassword(account({ password: '', passwordRef: 'email:a1' }))
		).resolves.toBeUndefined();
	});
});
