import { COWORK_AGENT_PRINCIPAL_ID } from '@core/constant/coworkAgent';
import { COWORK_NEW_PRINCIPAL_ID } from '@core/constant/coworkNew';
import { expect, it } from 'vitest';
import {
  capPeople,
  peopleBeforeAgents,
  placeAgentsAfterPeople,
} from './people-before-agents';

const viewer = 'cowork|viewer@example.com';
const person = 'cowork|person@example.com';
const codex = 'bot|00000000-0000-0000-0000-000000000101';
const self = (id: string) => id;

it.each([COWORK_AGENT_PRINCIPAL_ID, COWORK_NEW_PRINCIPAL_ID])(
  'lists Cowork (%s) first in @ menus and first among the agents in assignee menus',
  (cowork) => {
    const rows = [codex, person, cowork, viewer];
    expect(peopleBeforeAgents(rows, self, { viewerId: viewer })).toEqual([
      viewer,
      person,
      cowork,
      codex,
    ]);
    expect(
      peopleBeforeAgents(rows, self, { viewerId: viewer, mention: true })
    ).toEqual([cowork, viewer, person, codex]);
  }
);

it('leads an @ search with Cowork only while its name starts with the query', () => {
  const cowork = COWORK_NEW_PRINCIPAL_ID;
  const ranks = new Map([
    [person, 3],
    [cowork, 1],
    [codex, 1],
  ]);
  const rank = (id: string) => ranks.get(id) ?? -1;
  expect(placeAgentsAfterPeople([person], [codex, cowork], rank, self)).toEqual([
    person,
    codex,
    cowork,
  ]);
  expect(
    placeAgentsAfterPeople([person], [codex, cowork], rank, self, {
      mention: true,
    })
  ).toEqual([cowork, person, codex]);

  ranks.set(cowork, 0);
  expect(
    placeAgentsAfterPeople([person], [codex, cowork], rank, self, {
      mention: true,
    })
  ).toEqual([person, codex, cowork]);
});

it('caps people but keeps agents and the rows it is told to keep', () => {
  const contractor = 'cowork|contractor@example.com';
  const rows = [viewer, person, contractor, codex];
  expect(capPeople(rows, self, 1)).toEqual([viewer, codex]);
  expect(capPeople(rows, self, 1, (id) => id === contractor)).toEqual([
    viewer,
    contractor,
    codex,
  ]);
});
