import { describe, expect, it } from 'vitest';
import {
  defaultBranchFor,
  filterBranches,
  filterRepositories,
  orderBranches,
  orderRepositories,
  parseRepositoryInput,
  type ReachableRepository,
  repositoryLabel,
  repositoryShortName,
} from './repository';
import { repositoryLabel as sessionRepositoryLabel } from './session-code-details';

describe('parseRepositoryInput', () => {
  it('canonicalizes every way of naming a GitHub repository', () => {
    const expected = 'https://github.com/LarsLagauw/octropy-cowork';
    expect(parseRepositoryInput('LarsLagauw/octropy-cowork')).toBe(expected);
    expect(parseRepositoryInput(' github.com/LarsLagauw/octropy-cowork ')).toBe(expected);
    expect(parseRepositoryInput('https://github.com/LarsLagauw/octropy-cowork.git')).toBe(
      expected
    );
    expect(parseRepositoryInput('https://github.com/LarsLagauw/octropy-cowork/')).toBe(
      expected
    );
    expect(
      parseRepositoryInput('https://github.com/LarsLagauw/octropy-cowork/pull/12')
    ).toBe(expected);
    expect(parseRepositoryInput('git@github.com:LarsLagauw/octropy-cowork.git')).toBe(
      expected
    );
  });

  it('keeps other hosts as typed, minus the .git suffix', () => {
    expect(parseRepositoryInput('https://gitlab.com/group/project.git')).toBe(
      'https://gitlab.com/group/project'
    );
  });

  it('rejects text that is not a repository', () => {
    expect(parseRepositoryInput('')).toBeUndefined();
    expect(parseRepositoryInput('cowork')).toBeUndefined();
    expect(parseRepositoryInput('https://example.com')).toBeUndefined();
    expect(parseRepositoryInput('not a repo')).toBeUndefined();
  });
});

describe('repository names', () => {
  it('shows owner/repo and the bare name', () => {
    expect(repositoryLabel('https://github.com/LarsLagauw/octropy-cowork')).toBe(
      'LarsLagauw/octropy-cowork'
    );
    expect(repositoryShortName('https://github.com/LarsLagauw/octropy-cowork')).toBe(
      'cowork'
    );
    expect(repositoryLabel('https://gitlab.com/group/project.git')).toBe(
      'group/project'
    );
  });
});

const cowork: ReachableRepository = {
  url: 'https://github.com/LarsLagauw/octropy-cowork',
  defaultBranch: 'main',
};
const infra: ReachableRepository = {
  url: 'https://github.com/cowork/infra',
  defaultBranch: 'develop',
};
const scratch: ReachableRepository = {
  url: 'https://github.com/cowork/scratch',
};

describe('orderRepositories', () => {
  it('puts recents first, in their order, then the rest as listed', () => {
    expect(orderRepositories([infra, cowork, scratch], [scratch.url])).toEqual([
      scratch,
      infra,
      cowork,
    ]);
  });

  it('omits a recent the listing no longer carries, and dedupes by spelling', () => {
    expect(
      orderRepositories(
        [cowork],
        [
          'https://github.com/cowork/gone',
          'https://github.com/Cowork-Inc/COWORK',
        ]
      )
    ).toEqual([cowork]);
  });
});

describe('filterRepositories', () => {
  it('matches the owner/repo label and the url, ignoring case', () => {
    const all = [cowork, infra, scratch];
    expect(filterRepositories(all, '')).toEqual(all);
    expect(filterRepositories(all, 'INFRA')).toEqual([infra]);
    expect(filterRepositories(all, 'cowork/s')).toEqual([scratch]);
    expect(filterRepositories(all, 'github.com/LarsLagauw/octropy-cowork')).toEqual([
      cowork,
    ]);
    expect(filterRepositories(all, 'nothing')).toEqual([]);
  });
});

describe('defaultBranchFor', () => {
  it("starts on the repository's default branch, or main without one", () => {
    const all = [cowork, infra, scratch];
    expect(defaultBranchFor(all, infra.url)).toBe('develop');
    expect(defaultBranchFor(all, 'https://github.com/Cowork-Inc/Infra')).toBe(
      'develop'
    );
    expect(defaultBranchFor(all, scratch.url)).toBe('main');
    expect(defaultBranchFor(all, 'https://github.com/cowork/unlisted')).toBe(
      'main'
    );
    expect(defaultBranchFor(all, undefined)).toBe('main');
  });
});

describe('orderBranches', () => {
  it("puts the repository's default first when it is listed", () => {
    expect(orderBranches(['feature/a', 'main', 'develop'], 'main')).toEqual([
      'main',
      'feature/a',
      'develop',
    ]);
  });

  it('leaves GitHub order alone when the default is unknown or absent', () => {
    expect(orderBranches(['feature/a', 'develop'], 'main')).toEqual([
      'feature/a',
      'develop',
    ]);
    expect(orderBranches(['feature/a', 'develop'])).toEqual([
      'feature/a',
      'develop',
    ]);
  });
});

describe('filterBranches', () => {
  it('matches a branch name, ignoring case', () => {
    const all = ['main', 'develop', 'feature/Home'];
    expect(filterBranches(all, '')).toEqual(all);
    expect(filterBranches(all, 'DEV')).toEqual(['develop']);
    expect(filterBranches(all, 'home')).toEqual(['feature/Home']);
    expect(filterBranches(all, 'nothing')).toEqual([]);
  });
});

describe('repositoryLabel', () => {
  it.each([
    ['https://example.com/LarsLagauw/octropy-cowork', 'LarsLagauw/octropy-cowork'],
    ['https://example.com/LarsLagauw/octropy-cowork.git/', 'LarsLagauw/octropy-cowork'],
    ['git@example.com:LarsLagauw/octropy-cowork.git', 'LarsLagauw/octropy-cowork'],
    ['ssh://git@example.com/LarsLagauw/octropy-cowork.git', 'LarsLagauw/octropy-cowork'],
    [
      'https://token@example.com/LarsLagauw/octropy-cowork.git?key=private',
      'LarsLagauw/octropy-cowork',
    ],
    ['', undefined],
    ['not a repository URL', undefined],
    [null, undefined],
  ])('formats %s without credentials or transport details', (url, expected) => {
    expect(sessionRepositoryLabel(url)).toBe(expected);
  });
});
