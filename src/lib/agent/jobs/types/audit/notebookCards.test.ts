import { describe, it, expect } from 'vitest';
import type { NewCard } from '#lib/notebooks/api.ts';
import { auditNotebookCards, TRIAGE, type AuditResultFinding } from './notebookCards';

function finding(p: Partial<AuditResultFinding> & { title: string }): AuditResultFinding {
	return {
		title: p.title,
		location: p.location ?? 'a.rs',
		severity: p.severity ?? 'medium',
		category: p.category ?? null,
		consensus: p.consensus ?? 1,
		verdict: p.verdict ?? 'confirmed',
		evidence: p.evidence ?? null,
		detail: p.detail ?? null
	};
}

const rows = (card: NewCard) => (card.rows ?? []).map((r) => JSON.parse(r));
const columns = (card: NewCard) =>
	(JSON.parse(card.meta) as { columns: { id: string; type: string }[] }).columns;

describe('auditNotebookCards', () => {
	it('makes a summary, a findings table sorted by severity, and a not-verified table', () => {
		const cards = auditNotebookCards({
			numRuns: 5,
			findings: [
				finding({ location: 'a.rs', title: 'minor', severity: 'low', category: 'style' }),
				finding({
					location: 'b.rs',
					title: 'major',
					severity: 'high',
					consensus: 4,
					evidence: 'yes'
				}),
				finding({ location: 'c.rs', title: 'nope', verdict: 'refuted', evidence: 'not there' })
			]
		});
		expect(cards.map((c) => [c.kind, c.title])).toEqual([
			['text', 'Audit summary'],
			['table', 'Findings'],
			['table', 'Not verified']
		]);
		expect(cards[0].body).toBe('5 sample runs · **2 verified** of 3 distinct · 1 not verified');

		const findings = rows(cards[1]);
		expect(findings.map((r) => r.finding)).toEqual(['major', 'minor']);
		expect(findings[0]).toEqual({
			finding: 'major',
			location: 'b.rs',
			severity: 'high',
			runs: 4,
			verification: 'yes',
			triage: TRIAGE[0]
		});
		expect(columns(cards[1]).find((c) => c.id === 'triage')?.type).toBe('status');
		expect(columns(cards[1]).find((c) => c.id === 'runs')?.type).toBe('number');

		expect(rows(cards[2])).toEqual([
			{ finding: 'nope', location: 'c.rs', verdict: 'refuted', why: 'not there' }
		]);
	});

	it('says so, with no findings table, when nothing was verified', () => {
		const cards = auditNotebookCards({
			numRuns: 1,
			findings: [finding({ title: 'x', verdict: 'uncertain' })]
		});
		expect(cards.map((c) => c.title)).toEqual(['Audit summary', 'Not verified']);
		expect(cards[0].body).toContain('No findings survived source verification.');
	});

	it('makes nothing from a result that is not an audit', () => {
		expect(auditNotebookCards(null)).toEqual([]);
		expect(auditNotebookCards({ items: [] })).toEqual([]);
	});
});
