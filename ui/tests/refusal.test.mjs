// Refusals of a model's safety filter: `npm test`.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { parseError } from '../src/lib/providerError.ts';
import { consequence, program } from '../src/lib/refusal.ts';

test('an older host reports a refusal as an error, which is told in plain words', () => {
  const e = parseError('Refusal (cyber): Cyber safeguards flagged this message.');
  assert.ok(e.refusal && !e.limit && e.title.includes('safety filter for cybersecurity'));
  assert.deepEqual(e.details.map((d) => d.value), ['cyber', 'Cyber safeguards flagged this message.']);
  assert.ok(parseError('Refusal').refusal && parseError('Retries exhausted: Refusal (bio): x').refusal);
  assert.ok(!parseError('Refusal to connect').refusal);
});

test('the user learns where the chat goes before it goes there', () => {
  const r = { model: 'anthropic/claude-opus-5-6', category: 'cyber', at: 0 };
  assert.match(consequence(r, { model: 'own/pro', name: 'Pro', blind: true }), /whole chat then goes to another provider, own\..*cannot see images/);
  assert.match(consequence(r, { model: 'anthropic/claude-opus-4-8', name: 'Claude Opus 4.8' }), /stays with anthropic/);
  assert.match(program(r).url, /14604842/);
  assert.equal(program({ ...r, model: 'own/pro' }), undefined);
  assert.equal(program({ ...r, category: 'cryptanalysis' }), undefined);
});
