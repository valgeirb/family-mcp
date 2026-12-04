import { test, expect } from 'bun:test';
import assert from 'node:assert/strict';

import { scheduleInput, scheduleVariables } from '../src/api.js';

const utcToday = () => new Date().toISOString().slice(0, 10);

test('schedule variables always include filter.timeAfter', () => {
  const today = `${utcToday()}T00:00:00.000Z`;
  const omitted = scheduleVariables(scheduleInput.parse({}));

  assert.deepEqual(omitted, {
    first: 20,
    cursor: null,
    filter: { timeAfter: today },
  });

  const typesOnly = scheduleVariables(scheduleInput.parse({ types: ['TRAINING'] }));

  assert.deepEqual(typesOnly.filter, { timeAfter: today, eventTypes: ['TRAINING'] });
  expect(typesOnly.filter).not.toHaveProperty('timeBefore');

  const dated = scheduleVariables(
    scheduleInput.parse({ from: '2026-12-04', to: '2026-12-06', types: ['TRAINING'] }),
  );

  assert.deepEqual(dated.filter, {
    timeAfter: '2026-12-04T00:00:00.000Z',
    timeBefore: '2026-12-06T23:59:59.999Z',
    eventTypes: ['TRAINING'],
  });
});
