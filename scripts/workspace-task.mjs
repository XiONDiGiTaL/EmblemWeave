import { readFileSync, writeFileSync, rmSync, existsSync } from 'node:fs';
import { execFileSync } from 'node:child_process';

const PINNED_SHA = '050fe5ccf6497a195560b876d85d6e31921522c8';

function replaceOnce(text, search, replacement, label) {
  const first = text.indexOf(search);
  if (first === -1) throw new Error(`Missing replacement target: ${label}`);
  if (text.indexOf(search, first + 1) !== -1) throw new Error(`Duplicate replacement target: ${label}`);
  return text.slice(0, first) + replacement + text.slice(first + search.length);
}

const workflow = readFileSync('.github/workflows/protocol.yml', 'utf8');
if ((workflow.split('XiONDiGiTaL/protocol@' + PINNED_SHA).length - 1) !== 4) {
  throw new Error('Workflow does not contain the four pinned Protocol references');
}
if (!workflow.includes('protocol-push-${{ github.ref }}')) throw new Error('Missing push concurrency group');

let config = readFileSync('.github/protocol.yml', 'utf8');
const opsOld = [
  '    operations:',
  '      review:',
  '        enabled: true',
  '      issues:',
  '        enabled: true',
  '      intelligence:',
  '        enabled: true',
  ''
].join('\n');
const opsNew = [
  '    operations:',
  '      review:',
  '        enabled: true',
  '      issues:',
  '        enabled: true',
  '      intelligence:',
  '        enabled: true',
  '      push:',
  '        enabled: true',
  ''
].join('\n');
config = replaceOnce(config, opsOld, opsNew, 'ai operations');
if (config.includes('\npush_analysis:')) throw new Error('push_analysis already present');
if (!config.endsWith('\n')) config += '\n';
config += [
  '',
  'push_analysis:',
  '  enabled: true',
  '  repositories: [XiONDiGiTaL/EmblemWeave]',
  '  branches: [main]',
  '  minimum_severity: low',
  '  fail_check_on: high',
  '  ai:',
  '    enabled: true',
  '  max_changed_files: 300',
  '  max_retrieved_content: 2000000',
  '  max_commit_range: 250',
  '  duplicate_suppression: true',
  '  check_annotation_limit: 50',
  '  reanalysis: version_change',
  ''
].join('\n');
writeFileSync('.github/protocol.yml', config);

if (!existsSync('.workspace/protocol.md')) throw new Error('Missing .workspace/protocol.md');
writeFileSync('docs/PROTOCOL.md', readFileSync('.workspace/protocol.md', 'utf8'));

let test = readFileSync('tools/test_protocol_integration.py', 'utf8');
test = replaceOnce(test, 'PINNED_SHA = "8c66bbe710fdebe9fd4a0f0b3154b93ca2ff2490"', 'PINNED_SHA = "' + PINNED_SHA + '"', 'test pinned sha');
test = replaceOnce(test, 'self.assertEqual(len(protocol_uses), 3, uses)', 'self.assertEqual(len(protocol_uses), 4, uses)', 'protocol uses count');
test = replaceOnce(test,
  '        triggers = self.workflow["on"]\n',
  '        triggers = self.workflow["on"]\n        self.assertEqual(triggers["push"]["branches"], ["main"])\n',
  'push trigger assertion');
test = replaceOnce(test,
  '        self.assertEqual(set(jobs), {"review", "issues", "intelligence"})',
  '        self.assertEqual(set(jobs), {"review", "issues", "intelligence", "push"})',
  'job set assertion');
test = replaceOnce(test,
  '        self.assertEqual(\n            jobs["issues"]["if"],\n            "github.event_name == \'issues\' && github.event.action == \'opened\'",\n        )\n',
  '        self.assertEqual(\n            jobs["issues"]["if"],\n            "github.event_name == \'issues\' && github.event.action == \'opened\'",\n        )\n        self.assertEqual(jobs["push"]["if"], "github.event_name == \'push\'")\n',
  'push job if assertion');
test = replaceOnce(test,
  '        self.assertEqual(\n            jobs["intelligence"]["permissions"],\n            {"contents": "read", "pull-requests": "read", "issues": "read"},\n        )\n',
  '        self.assertEqual(\n            jobs["intelligence"]["permissions"],\n            {"contents": "read", "pull-requests": "read", "issues": "read"},\n        )\n        self.assertEqual(\n            jobs["push"]["permissions"],\n            {"contents": "read", "checks": "write"},\n        )\n',
  'push permissions assertion');
const pushTest = [
  '    def test_push_analysis_configuration_and_concurrency(self) -> None:',
  '        push_config = self.config["push_analysis"]',
  '        self.assertIs(push_config["enabled"], True)',
  '        self.assertEqual(push_config["repositories"], ["XiONDiGiTaL/EmblemWeave"])',
  '        self.assertEqual(push_config["branches"], ["main"])',
  '        self.assertEqual(push_config["minimum_severity"], "low")',
  '        self.assertEqual(push_config["fail_check_on"], "high")',
  '        self.assertIs(push_config["ai"]["enabled"], True)',
  '        self.assertIs(push_config["duplicate_suppression"], True)',
  '        self.assertEqual(push_config["reanalysis"], "version_change")',
  '        self.assertIs(self.config["pull_requests"]["ai"]["operations"]["push"]["enabled"], True)',
  '        push_job = self.workflow["jobs"]["push"]',
  '        self.assertEqual(push_job["concurrency"]["group"], "protocol-push-${{ github.ref }}")',
  '        self.assertIs(push_job["concurrency"]["cancel-in-progress"], False)',
  '        self.assertEqual(push_job["permissions"], {"contents": "read", "checks": "write"})',
  '        self.assertIn("XiONDiGiTaL/protocol@" + PINNED_SHA, self.workflow_text)',
  '',
  ''
].join('\n');
test = replaceOnce(test,
  '    def test_issue_configuration_never_comments_closes_or_edits_issues(self) -> None:\n',
  pushTest + '    def test_issue_configuration_never_comments_closes_or_edits_issues(self) -> None:\n',
  'push test insertion');
test = replaceOnce(test,
  '            "does not edit, comment on, or close issues",\n        ):\n',
  '            "does not edit, comment on, or close issues",\n            "PRØTOCOL / Push Analysis",\n            "protocol-push-${{ github.ref }}",\n            "checks: write",\n        ):\n',
  'docs phrase tuple');
writeFileSync('tools/test_protocol_integration.py', test);

rmSync('.workspace', { recursive: true, force: true });

execFileSync('python3', ['-m', 'unittest', 'tools.test_protocol_integration', '-v'], { stdio: 'inherit' });

const git = (args) => execFileSync('git', args, { stdio: 'inherit' });
git(['config', 'user.name', 'XiONDiGiTaL']);
git(['config', 'user.email', '53795273+XiONDiGiTaL@users.noreply.github.com']);
git(['add', '.github/protocol.yml', 'docs/PROTOCOL.md', 'tools/test_protocol_integration.py']);
git(['commit', '-m', 'feat(protocol): add push analysis integration']);
git(['push', 'origin', 'HEAD:feature/protocol-push-analysis']);
console.log('Committed and pushed EmblemWeave Protocol push analysis integration.');
