'use strict';

(() => {
  const $ = id => document.getElementById(id);
  const API = '/api/v1/';
  const VERIFY_URL = 'https://github.com/login/device';
  const state = {
    csrf: null,
    ready: false,
    stopped: false,
    sessionState: null,
    reauthReason: '',
    account: null,
    generation: null,
    epoch: 0,
    busy: false,
    pendingAuth: false,
    authSerial: 0,
    repos: [],
    repoPage: 1,
    repoNext: null,
    branches: [],
    branchPage: 1,
    branchNext: null,
    comparison: null,
    inspection: null,
    reviewers: [],
    reviewerNext: null,
    reviewerQuery: '',
    selectedReviewers: new Map(),
    savedReviewerLogins: [],
    draft: {},
    uncertain: false,
    confirming: false,
  };
  const sessionChannel = typeof BroadcastChannel === 'function'
    ? new BroadcastChannel('github-pr-tool-session-v1')
    : null;
  let pollTimer = null;
  let resolvePollWait = null;

  function cancelPollWait() {
    if (pollTimer !== null) {
      clearTimeout(pollTimer);
      pollTimer = null;
    }
    if (resolvePollWait) {
      const resolve = resolvePollWait;
      resolvePollWait = null;
      resolve();
    }
  }

  function pollDelay(milliseconds) {
    return new Promise(resolve => {
      resolvePollWait = resolve;
      pollTimer = setTimeout(() => {
        pollTimer = null;
        resolvePollWait = null;
        resolve();
      }, milliseconds);
    });
  }

  class RequestError extends Error {
    constructor(code, message) {
      super(message || 'The request could not be completed.');
      this.code = code || 'request_failed';
    }
  }

  function setStatus(message, type = '') {
    $('status').hidden = !message;
    $('status').className = `status ${type}`;
    $('statusText').textContent = message;
  }

  function showError(error) {
    const message = error instanceof RequestError
      ? error.message
      : 'The request could not be completed. Check the local service and try again.';
    setStatus(message, 'error');
    if (error instanceof RequestError && error.code === 'session_changed') {
      resetRemoteState();
      refreshSession().catch(showError);
    }
    if (error instanceof RequestError && error.code === 'github_auth_failed') {
      state.account = null;
      state.epoch += 1;
      clearRemoteState();
      render();
      announceSessionChange(Number.isInteger(state.generation) ? state.generation + 1 : 0);
      refreshSession().catch(() => {});
    }
  }

  function announceSessionChange(generation) {
    if (sessionChannel) sessionChannel.postMessage({type: 'session-changed', generation});
  }

  async function post(action, data = {}, options = {}) {
    const headers = {
      'Content-Type': 'application/json',
      'X-PRTool-Request': '1',
    };
    if (options.csrf !== false && state.csrf) headers['X-PRTool-CSRF'] = state.csrf;
    const response = await fetch(API + action, {
      method: 'POST',
      mode: 'same-origin',
      credentials: 'same-origin',
      cache: 'no-store',
      headers,
      body: JSON.stringify(data),
    });
    let payload;
    try {
      payload = await response.json();
    } catch {
      throw new RequestError('invalid_response', 'The local service returned an invalid response.');
    }
    if (!response.ok || !payload || payload.ok !== true) {
      const error = payload && payload.error;
      throw new RequestError(error && error.code, error && error.message);
    }
    return payload.data;
  }

  function withBusy(message, fn) {
    if (state.busy) return Promise.resolve();
    state.busy = true;
    render();
    setStatus(message, 'busy');
    return Promise.resolve()
      .then(fn)
      .catch(showError)
      .finally(() => {
        state.busy = false;
        render();
      });
  }

  function currentEpoch() {
    return state.epoch;
  }

  function resetRemoteState() {
    state.epoch += 1;
    clearRemoteState();
    render();
  }

  function clearRemoteState() {
    state.repos = [];
    state.repoPage = 1;
    state.repoNext = null;
    state.branches = [];
    state.branchPage = 1;
    state.branchNext = null;
    state.comparison = null;
    state.inspection = null;
    state.reviewers = [];
    state.reviewerNext = null;
    state.reviewerQuery = '';
    state.selectedReviewers.clear();
    state.savedReviewerLogins = [];
    state.uncertain = false;
    state.confirming = false;
    $('title').value = '';
    $('body').value = '';
    $('repo').replaceChildren(new Option('Choose a repository / 选择仓库', ''));
    $('base').replaceChildren(new Option('Choose a base branch / 选择目标分支', ''));
    $('source').replaceChildren(new Option('Choose a source branch / 选择来源分支', ''));
    $('fileList').replaceChildren();
    $('patch').textContent = 'Choose a changed file to view its remote patch. / 选择变更文件以查看远程差异。';
    $('candidateList').replaceChildren();
    $('selectedReviewers').replaceChildren();
    $('deviceCode').textContent = '';
    $('devicePanel').hidden = true;
    $('comparisonSummary').textContent = 'Compare remote branches to review changes. / 比较远程分支以查看变更。';
    $('inspectionSummary').textContent = '';
    $('createSummary').textContent = '';
    $('inspectionLink').hidden = true;
    $('inspectionLink').removeAttribute('href');
    $('createLink').hidden = true;
    $('createLink').removeAttribute('href');
    $('reviewerOutcome').textContent = '';
    $('repoPageStatus').textContent = '';
    $('branchPageStatus').textContent = '';
    $('reviewerStatus').textContent = '';
  }

  function selectedRepo() {
    return $('repo').value;
  }

  function selectedBase() {
    return $('base').value;
  }

  function selectedSource() {
    return $('source').value;
  }

  function signedIn() {
    return state.sessionState === 'authenticated' && Boolean(state.account);
  }

  function hasUnverifiedReviewers() {
    return [...state.selectedReviewers.values()].some(reviewer => !reviewer.verified);
  }

  function canInspect() {
    return Boolean(signedIn() && state.comparison && state.comparison.complete && selectedRepo()
      && selectedBase() && selectedSource() && selectedBase() !== selectedSource()
      && !state.busy);
  }

  function canCreate() {
    return Boolean(canInspect() && state.inspection
      && !state.inspection.exists
      && state.inspection.comparison_revision === state.comparison.revision
      && Number.isInteger(state.comparison.ahead_by)
      && state.comparison.ahead_by > 0
      && $('title').value.trim()
      && [...state.selectedReviewers.values()].every(reviewer => reviewer.verified)
      && !state.uncertain);
  }

  function appendOption(select, value, label) {
    const option = document.createElement('option');
    option.value = value;
    option.textContent = label;
    select.append(option);
  }

  function updateOptions(select, placeholder, items, valueFor, labelFor, selectedValue = '') {
    select.replaceChildren(new Option(placeholder, ''));
    for (const item of items) appendOption(select, valueFor(item), labelFor(item));
    if (selectedValue && [...select.options].some(option => option.value === selectedValue)) {
      select.value = selectedValue;
    }
  }

  function renderSelectedReviewers() {
    const list = $('selectedReviewers');
    list.replaceChildren();
    for (const reviewer of state.selectedReviewers.values()) {
      const item = document.createElement('li');
      const name = document.createElement('span');
      name.textContent = `${reviewer.login}${reviewer.verified ? '' : ' · unverified / 尚未验证'}`;
      const remove = document.createElement('button');
      remove.type = 'button';
      remove.className = 'quiet remove-reviewer';
      remove.textContent = 'Remove / 移除';
      remove.setAttribute('aria-label', `Remove reviewer ${reviewer.login}`);
      remove.disabled = state.busy;
      remove.addEventListener('click', () => {
        state.selectedReviewers.delete(reviewer.login);
        state.savedReviewerLogins = state.savedReviewerLogins.filter(
          login => login.toLowerCase() !== reviewer.login.toLowerCase());
        renderSelectedReviewers();
        render();
      });
      item.append(name, remove);
      list.append(item);
    }
  }

  function renderCandidates() {
    const list = $('candidateList');
    list.replaceChildren();
    for (const candidate of state.reviewers) {
      const button = document.createElement('button');
      button.type = 'button';
      button.className = 'candidate';
      const displayName = candidate.name ? `${candidate.login} — ${candidate.name}` : candidate.login;
      button.textContent = displayName;
      button.disabled = state.busy || state.selectedReviewers.has(candidate.login);
      button.addEventListener('click', () => {
        state.selectedReviewers.set(candidate.login, {login: candidate.login, verified: true});
        state.savedReviewerLogins = state.savedReviewerLogins.filter(
          login => login.toLowerCase() !== candidate.login.toLowerCase());
        renderSelectedReviewers();
        render();
      });
      list.append(button);
    }
  }

  function authMessage() {
    switch (state.sessionState) {
      case 'signed_out':
        return 'Not signed in. Page access only creates a local browser session and does not grant GitHub authorization. Sign in with GitHub to continue. / 尚未登录；打开页面只建立本地浏览器会话，不会授予 GitHub 授权。请使用 GitHub 登录。';
      case 'authenticated':
        return `GitHub authorization verified for ${state.account}. / 已为 ${state.account} 验证 GitHub 授权。`;
      case 'reauth_required': {
        const reason = state.reauthReason ? ` (${state.reauthReason})` : '';
        return `GitHub authorization must be renewed${reason}. Sign in again to continue. / GitHub 授权需要重新获取；请重新登录。`;
      }
      case 'verification_unavailable':
        return 'GitHub could not be reached to verify the saved authorization. No GitHub action is available until verification succeeds. / 无法连接 GitHub 验证已保存授权；验证成功前无法执行 GitHub 操作。请重试。';
      case 'storage_error':
        return 'The local authorization could not be read or written safely. No GitHub action is available. Check the runtime directory permissions, then restart the local service. / 本地授权无法安全读取或写入；无法执行 GitHub 操作。请检查运行时目录权限后重启本地服务。';
      default:
        return 'Checking saved authorization… / 正在检查已保存授权…';
    }
  }

  function render() {
    const canSignIn = !state.stopped
      && (state.sessionState === 'signed_out' || state.sessionState === 'reauth_required');
    const active = !state.stopped && signedIn();
    $('accountName').textContent = signedIn()
      ? `Signed in as ${state.account} / 已登录 ${state.account}`
      : 'Not signed in / 尚未登录';
    $('authStateMessage').textContent = state.stopped
      ? 'The local service is stopping. Restart it from the launcher to use the tool again. / 本地服务正在停止；请从启动器重新启动。'
      : authMessage();
    $('signin').disabled = !canSignIn || state.busy || state.pendingAuth;
    $('cancelSignin').disabled = !state.pendingAuth;
    $('retrySession').hidden = state.stopped || state.sessionState !== 'verification_unavailable';
    $('retrySession').disabled = state.busy;
    $('signout').disabled = !signedIn() || state.busy;
    $('loadRepos').disabled = !active || state.busy;
    $('moreRepos').disabled = !active || state.busy || !state.repoNext;
    $('moreBranches').disabled = !active || state.busy || !state.branchNext;
    $('repo').disabled = !active || state.busy;
    $('base').disabled = !active || state.busy || !state.branches.length;
    $('source').disabled = !active || state.busy || !state.branches.length;
    $('compare').disabled = !active || state.busy || !selectedRepo()
      || !selectedBase() || !selectedSource() || selectedBase() === selectedSource();
    $('inspect').disabled = !canInspect();
    $('create').disabled = !canCreate() || state.confirming;
    $('confirmCreate').disabled = state.busy || !canCreate();
    $('cancelCreate').disabled = state.busy;
    $('confirmationPanel').hidden = !state.confirming;
    $('saveDraft').disabled = !active || state.busy;
    $('searchReviewers').disabled = !active || state.busy || !selectedRepo()
      || !$('reviewerQuery').value.trim();
    $('moreReviewers').disabled = !active || state.busy || !state.reviewerNext;
    $('stopService').disabled = state.stopped || !state.ready || state.busy;
    $('readLogs').disabled = state.stopped || !state.ready || state.busy;
    $('title').disabled = !active || state.busy || state.confirming;
    $('body').disabled = !active || state.busy || state.confirming;
    renderSelectedReviewers();
    renderCandidates();
  }

  async function refreshSession() {
    const result = await post('session/status', {}, {csrf: false});
    if (typeof result.csrf === 'string' && result.csrf) state.csrf = result.csrf;
    if (state.generation !== null && result.generation !== state.generation) {
      state.epoch += 1;
      clearRemoteState();
    }
    const wasAuthenticated = state.sessionState === 'authenticated';
    state.generation = result.generation;
    state.ready = true;
    state.stopped = false;
    state.sessionState = typeof result.state === 'string'
      ? result.state
      : (result.authenticated ? 'authenticated' : 'signed_out');
    state.account = state.sessionState === 'authenticated' && result.authenticated
      ? result.account
      : null;
    state.reauthReason = typeof result.reauth_reason === 'string' ? result.reauth_reason : '';
    $('loggingWarning').hidden = Boolean(result.persistent_logging);
    if (wasAuthenticated && state.sessionState !== 'authenticated') {
      state.epoch += 1;
      clearRemoteState();
    }
    render();
    if (state.sessionState === 'authenticated' && state.account) {
      await loadDraft();
      await loadRepositories(false);
    } else if (state.sessionState === 'signed_out') {
      setStatus('Sign in with GitHub to load repositories. / 请登录 GitHub 以加载仓库。');
    } else if (state.sessionState === 'reauth_required') {
      setStatus('GitHub authorization must be renewed. Sign in with GitHub to continue. / GitHub 授权需要重新获取；请重新登录。');
    } else if (state.sessionState === 'verification_unavailable') {
      setStatus('GitHub could not be reached to verify the saved authorization. Retry verification. / 无法连接 GitHub 验证已保存授权；请重试验证。', 'error');
    } else if (state.sessionState === 'storage_error') {
      setStatus('The local authorization could not be read or written safely. No GitHub action is available. / 本地授权无法安全读取或写入；无法执行 GitHub 操作。', 'error');
    }
  }

  async function beginSignIn() {
    cancelPollWait();
    resetRemoteState();
    state.account = null;
    state.pendingAuth = false;
    state.authSerial += 1;
    render();
    await withBusy('Starting GitHub Device Flow… / 正在启动 GitHub 设备授权…', async () => {
      const result = await post('auth/device/start');
      state.generation = result.generation;
      announceSessionChange(result.generation);
      state.pendingAuth = true;
      const serial = ++state.authSerial;
      $('deviceCode').textContent = result.user_code;
      $('verifyLink').href = VERIFY_URL;
      $('devicePanel').hidden = false;
      setStatus('Enter this temporary code on GitHub. It is not saved by this page. / 请在 GitHub 输入此临时代码；本页面不会保存。', 'busy');
      render();
      pollDeviceFlow(serial, result.interval, result.expires_in).catch(showError);
    });
  }

  async function pollDeviceFlow(serial, interval, expiresIn) {
    const expiresAt = Date.now() + Math.max(1, expiresIn) * 1000;
    while (state.pendingAuth && serial === state.authSerial && Date.now() < expiresAt) {
      await pollDelay(Math.max(1, interval) * 1000);
      if (!state.pendingAuth || serial !== state.authSerial) return;
      try {
        const result = await post('auth/device/poll');
        if (!state.pendingAuth || serial !== state.authSerial) {
          if (result.state === 'authorized') {
            const currentSession = await post('session/status', {}, {csrf: false});
            if (currentSession.authenticated && currentSession.generation === result.generation) {
              state.sessionState = 'authenticated';
              state.account = currentSession.account;
              state.generation = currentSession.generation;
              announceSessionChange(currentSession.generation);
              render();
              setStatus('Authorization completed before cancellation. / 授权已在取消操作前完成。');
              await loadDraft();
              await loadRepositories(false);
            } else {
              await refreshSession();
            }
          }
          return;
        }
        interval = result.interval || interval;
        if (result.state === 'authorized') {
          state.pendingAuth = false;
          $('devicePanel').hidden = true;
          $('deviceCode').textContent = '';
          state.sessionState = 'authenticated';
          state.account = result.account;
          state.generation = result.generation;
          announceSessionChange(result.generation);
          resetRemoteState();
          setStatus(`Signed in as ${result.account}. / 已登录 ${result.account}。`);
          render();
          await loadDraft();
          await loadRepositories(false);
          return;
        }
      } catch (error) {
        if (serial !== state.authSerial) return;
        state.pendingAuth = false;
        $('deviceCode').textContent = '';
        $('devicePanel').hidden = true;
        render();
        throw error;
      }
    }
    if (serial === state.authSerial && state.pendingAuth) {
      state.pendingAuth = false;
      $('deviceCode').textContent = '';
      $('devicePanel').hidden = true;
      render();
      setStatus('The authorization request expired. Start sign-in again. / 授权请求已过期，请重新登录。', 'error');
    }
  }

  async function cancelSignIn() {
    const serial = state.authSerial;
    state.pendingAuth = false;
    state.authSerial += 1;
    cancelPollWait();
    $('deviceCode').textContent = '';
    $('devicePanel').hidden = true;
    render();
    try {
      await post('auth/device/cancel');
      if (serial + 1 === state.authSerial) {
        setStatus('Sign-in cancelled. / 已取消登录。');
      }
    } catch (error) {
      showError(error);
    }
  }

  async function signOut() {
    await withBusy('Signing out… / 正在退出…', async () => {
      const cancelPending = state.pendingAuth;
      state.pendingAuth = false;
      state.authSerial += 1;
      cancelPollWait();
      if (cancelPending) await post('auth/device/cancel');
      const result = await post('session/logout');
      state.sessionState = 'signed_out';
      state.reauthReason = '';
      state.account = null;
      state.generation = result.generation;
      announceSessionChange(state.generation);
      state.pendingAuth = false;
      state.authSerial += 1;
      resetRemoteState();
      setStatus('Signed out. Authorization must be started again to continue. / 已退出；继续操作需要重新授权。');
    });
  }

  async function loadDraft() {
    const epoch = currentEpoch();
    const result = await post('preferences/load');
    if (epoch !== currentEpoch()) return;
    state.draft = result.draft || {};
    $('title').value = typeof state.draft.title === 'string' ? state.draft.title : '';
    $('body').value = typeof state.draft.body === 'string' ? state.draft.body : '';
    const logins = Array.isArray(state.draft.reviewers)
      ? state.draft.reviewers.filter(login => typeof login === 'string')
      : [];
    state.selectedReviewers.clear();
    state.savedReviewerLogins = [...logins];
    for (const login of logins) {
      state.selectedReviewers.set(login, {login, verified: false});
    }
    renderSelectedReviewers();
    if (typeof state.draft.repository === 'string' && state.draft.repository) {
      $('repoPageStatus').textContent = 'Saved repository will be checked against this account. / 将按当前账户验证已保存仓库。';
    }
    render();
  }

  async function loadRepositories(append) {
    if (!state.account) return;
    const epoch = currentEpoch();
    const page = append ? state.repoNext : 1;
    if (!page) return;
    const priorRepo = selectedRepo() || state.draft.repository || '';
    const result = await post('repositories/list', {page});
    if (epoch !== currentEpoch()) return;
    const received = Array.isArray(result.repositories) ? result.repositories : [];
    const seen = new Set(state.repos.map(item => item.full_name));
    for (const repo of received) {
      if (!seen.has(repo.full_name)) {
        state.repos.push(repo);
        seen.add(repo.full_name);
      }
    }
    state.repoPage = result.page;
    state.repoNext = result.next_page;
    updateOptions($('repo'), 'Choose a repository / 选择仓库', state.repos,
      item => item.full_name,
      item => `${item.full_name}${item.private ? ' · private' : ''}`,
      priorRepo);
    $('repoPageStatus').textContent = result.complete
      ? `${state.repos.length} repositories loaded / 已加载 ${state.repos.length} 个仓库`
      : 'More repositories are available. / 还有更多仓库。';
    if (priorRepo && selectedRepo() === priorRepo && !state.branches.length) {
      const savedPairMatches = selectedRepo() === state.draft.repository;
      await loadBranches(false,
        savedPairMatches ? state.draft.base_branch : '',
        savedPairMatches ? state.draft.source_branch : '');
    } else if (state.draft.repository && selectedRepo() !== state.draft.repository) {
      $('repoPageStatus').textContent = result.complete
        ? 'The saved repository is unavailable to this account. Its draft values were preserved. / 当前账户无法访问已保存仓库；草稿已保留。'
        : 'Load more repositories to revalidate the saved selection. / 加载更多仓库以验证已保存选择。';
    }
    render();
  }

  async function loadBranches(append, preferredBase = '', preferredSource = '') {
    const repository = selectedRepo();
    if (!repository || !state.account) return;
    const epoch = currentEpoch();
    const page = append ? state.branchNext : 1;
    if (!page) return;
    if (!append) {
      state.branches = [];
      state.branchNext = null;
      state.comparison = null;
      state.inspection = null;
      $('base').replaceChildren(new Option('Choose a base branch / 选择目标分支', ''));
      $('source').replaceChildren(new Option('Choose a source branch / 选择来源分支', ''));
    }
    const result = await post('repositories/branches', {repository, page});
    if (epoch !== currentEpoch() || repository !== selectedRepo()) return;
    const seen = new Set(state.branches.map(item => item.name));
    for (const branch of result.branches || []) {
      if (!seen.has(branch.name)) {
        state.branches.push(branch);
        seen.add(branch.name);
      }
    }
    state.branchPage = result.page;
    state.branchNext = result.next_page;
    updateOptions($('base'), 'Choose a base branch / 选择目标分支', state.branches,
      item => item.name, item => item.name, preferredBase || $('base').value);
    updateOptions($('source'), 'Choose a source branch / 选择来源分支', state.branches,
      item => item.name, item => item.name, preferredSource || $('source').value);
    const savedBranches = repository === state.draft.repository
      ? [state.draft.base_branch, state.draft.source_branch].filter(value => typeof value === 'string' && value)
      : [];
    const missingSavedBranches = savedBranches.filter(
      name => !state.branches.some(branch => branch.name === name));
    if (missingSavedBranches.length) {
      $('branchPageStatus').textContent = result.complete
        ? 'A saved branch is no longer available. Its draft value was preserved but is not selected. / 已保存分支当前不可用；草稿值已保留，但未选中。'
        : 'Load more branches to revalidate the saved branch selection. / 加载更多分支以验证已保存分支。';
    } else {
      $('branchPageStatus').textContent = result.complete
        ? `${state.branches.length} remote branches loaded / 已加载 ${state.branches.length} 个远程分支`
        : 'More branches are available. / 还有更多分支。';
    }
    await revalidateSavedReviewers(epoch, repository);
    render();
  }

  async function revalidateSavedReviewers(epoch, repository) {
    if (!state.savedReviewerLogins.length) return;
    $('reviewerStatus').textContent = 'Rechecking saved reviewers against this repository… / 正在当前仓库重新验证已保存审核人…';
    const pending = [...state.savedReviewerLogins];
    for (const login of pending) {
      if (epoch !== currentEpoch() || repository !== selectedRepo()) return;
      try {
        const result = await post('reviewers/search', {repository, query: login});
        if (epoch !== currentEpoch()) return;
        const match = (result.reviewers || []).find(item => item.login.toLowerCase() === login.toLowerCase());
        if (match) {
          state.selectedReviewers.set(login, {login: match.login, verified: true});
          state.savedReviewerLogins = state.savedReviewerLogins.filter(
            saved => saved.toLowerCase() !== login.toLowerCase());
        }
      } catch {
        // Keep the saved choice visible and unverified; never silently drop it.
      }
    }
    if (epoch === currentEpoch()) {
      $('reviewerStatus').textContent = hasUnverifiedReviewers()
        ? 'Some saved reviewers could not be verified. Search and select a current assignable candidate. / 部分已保存审核人尚未验证，请从当前可分配候选人中重新选择。'
        : 'Saved reviewer selections were revalidated for this repository. / 已按当前仓库重新验证审核人。';
      render();
    }
  }

  function invalidateComparison() {
    state.comparison = null;
    state.inspection = null;
    state.uncertain = false;
    state.confirming = false;
    $('fileList').replaceChildren();
    $('patch').textContent = 'Run a new comparison to view remote patches. / 请重新比较以查看远程差异。';
    $('inspectionSummary').textContent = '';
    $('createSummary').textContent = '';
    $('remoteDraftNotice').hidden = true;
    render();
  }

  async function compareBranches() {
    const repository = selectedRepo();
    const base = selectedBase();
    const source = selectedSource();
    if (!repository || !base || !source || base === source) return;
    const epoch = currentEpoch();
    invalidateComparison();
    await withBusy('Comparing remote branches… / 正在比较远程分支…', async () => {
      const result = await post('comparison/run', {repository, base, source});
      if (epoch !== currentEpoch() || repository !== selectedRepo()
          || base !== selectedBase() || source !== selectedSource()) return;
      state.comparison = {...result, revision: result.revision};
      state.inspection = null;
      state.uncertain = false;
      state.confirming = false;
      if (typeof result.default_title === 'string' && result.default_title) {
        $('title').value = result.default_title;
        $('body').value = typeof result.default_body === 'string' ? result.default_body : '';
        $('remoteDraftNotice').hidden = false;
      }
      const completeness = result.complete
        ? 'Complete comparison / 比较完整'
        : 'Incomplete comparison; pull-request actions stay disabled. / 比较不完整；已禁用 PR 操作。';
      $('comparisonSummary').textContent =
        `${completeness} · ${result.status || 'unknown'} · +${result.ahead_by ?? '?'} / -${result.behind_by ?? '?'} commits`;
      renderFiles(result.files || []);
      if (!result.complete) setStatus('GitHub returned an incomplete comparison. Creation is disabled. / GitHub 比较结果不完整，无法创建 PR。', 'error');
      else setStatus('Remote comparison is ready. / 远程比较已就绪。');
      render();
    });
  }

  function renderFiles(files) {
    const list = $('fileList');
    list.replaceChildren();
    if (!files.length) {
      const empty = document.createElement('li');
      empty.textContent = 'No changed files were returned. / 没有变更文件。';
      list.append(empty);
      return;
    }
    for (const file of files) {
      const item = document.createElement('li');
      const button = document.createElement('button');
      button.type = 'button';
      button.className = 'file-row';
      const meta = `${file.status || 'changed'} · +${file.additions ?? '?'} / −${file.deletions ?? '?'}`;
      button.textContent = `${file.filename} — ${meta}`;
      button.setAttribute('aria-label', `View remote patch for ${file.filename}`);
      button.addEventListener('click', () => loadFilePatch(file.filename, button));
      item.append(button);
      list.append(item);
    }
  }

  async function loadFilePatch(filename, button) {
    if (!state.comparison) return;
    const selected = state.comparison.files.find(file => file.filename === filename);
    if (!selected || selected.patch_status !== 'available' || typeof selected.patch !== 'string') {
      $('patch').textContent = selected && selected.patch_status === 'oversized'
        ? 'This patch is too large to display safely. / 差异过大，无法安全显示。'
        : 'GitHub did not provide a patch for this file. / GitHub 未提供此文件的差异。';
      return;
    }
    $('patch').textContent = selected.patch;
  }

  async function searchReviewers(append = false) {
    const repository = selectedRepo();
    const query = append ? state.reviewerQuery : $('reviewerQuery').value.trim();
    if (!repository || !query) return;
    const epoch = currentEpoch();
    const cursor = append ? state.reviewerNext : null;
    if (!append) {
      state.reviewers = [];
      state.reviewerNext = null;
      state.reviewerQuery = query;
    }
    await withBusy('Searching assignable reviewers… / 正在搜索可分配审核人…', async () => {
      const result = await post('reviewers/search', {repository, query, cursor});
      if (epoch !== currentEpoch() || repository !== selectedRepo()
          || (!append && query !== $('reviewerQuery').value.trim())) return;
      const seen = new Set(state.reviewers.map(item => item.login.toLowerCase()));
      for (const reviewer of result.reviewers || []) {
        if (!seen.has(reviewer.login.toLowerCase())) state.reviewers.push(reviewer);
      }
      state.reviewerNext = result.next_cursor;
      $('reviewerStatus').textContent = result.complete
        ? `${state.reviewers.length} assignable candidates / ${state.reviewers.length} 位可分配候选人`
        : 'More matches are available. / 还有更多候选人。';
      render();
    });
  }

  function draftValues() {
    const selectedRepository = selectedRepo();
    const savedContextMatches = !selectedRepository || selectedRepository === state.draft.repository;
    return {
      repository: selectedRepository || (typeof state.draft.repository === 'string' ? state.draft.repository : ''),
      base_branch: selectedBase() || (savedContextMatches && typeof state.draft.base_branch === 'string' ? state.draft.base_branch : ''),
      source_branch: selectedSource() || (savedContextMatches && typeof state.draft.source_branch === 'string' ? state.draft.source_branch : ''),
      title: $('title').value,
      body: $('body').value,
      reviewers: [...state.selectedReviewers.keys()],
    };
  }

  async function saveDraft() {
    await withBusy('Saving this PR draft… / 正在保存 PR 草稿…', async () => {
      const result = await post('preferences/save', {draft: draftValues()});
      state.draft = result.draft || draftValues();
      setStatus('Draft saved locally. Authorization values are not included. / 草稿已保存在本机；不包含授权信息。');
    });
  }

  async function inspectPullRequest() {
    if (!state.comparison || !canInspect()) return;
    const epoch = currentEpoch();
    const snapshot = state.comparison;
    state.inspection = null;
    state.uncertain = false;
    $('inspectionSummary').textContent = 'Inspecting for an existing open pull request… / 正在检查是否已有打开的 PR…';
    await withBusy('Checking for a matching open pull request… / 正在检查匹配的开放 PR…', async () => {
      const result = await post('pull-requests/inspect', {
        repository: selectedRepo(),
        base: selectedBase(),
        source: selectedSource(),
        revision: snapshot.revision,
      });
      if (epoch !== currentEpoch() || state.comparison !== snapshot) return;
      state.inspection = result;
      if (result.exists) {
        $('inspectionSummary').textContent = 'A matching open pull request already exists. No create action is available. / 已有匹配的开放 PR，不会重复创建。';
        showPullRequestLink(result.pull_request, $('inspectionLink'));
      } else {
        $('inspectionSummary').textContent = 'No matching open pull request was found. Review the details before explicitly creating one. / 未发现匹配 PR；请核对后再明确创建。';
        $('inspectionLink').hidden = true;
      }
      render();
    });
  }

  function showPullRequestLink(pr, link) {
    const url = pr && typeof pr.url === 'string' ? pr.url : '';
    if (!/^https:\/\/github\.com\/[A-Za-z0-9_-]+\/[A-Za-z0-9_.-]+\/pull\/\d+$/.test(url)) {
      link.hidden = true;
      link.removeAttribute('href');
      return;
    }
    link.href = url;
    link.textContent = `View PR #${pr.number} / 查看 PR #${pr.number}`;
    link.hidden = false;
  }

  function newAttemptId() {
    const bytes = new Uint8Array(24);
    crypto.getRandomValues(bytes);
    return Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('');
  }

  function reviewCreate() {
    if (!canCreate() || state.confirming) return;
    state.confirming = true;
    const comparison = state.comparison;
    $('confirmationRepository').textContent = selectedRepo();
    $('confirmationBase').textContent = selectedBase();
    $('confirmationSource').textContent = selectedSource();
    $('confirmationShas').textContent =
      typeof comparison.base_sha === 'string' && typeof comparison.source_sha === 'string'
        ? `${comparison.base_sha.slice(0, 7)}...${comparison.source_sha.slice(0, 7)}`
        : 'Unavailable / 不可用';
    $('confirmationInspection').textContent =
      'No matching open pull request / 未发现匹配 PR';
    const reviewers = [...state.selectedReviewers.keys()];
    $('confirmationReviewers').textContent = reviewers.length ? reviewers.join(', ') : 'None / 无';
    $('confirmationTitle').textContent = $('title').value;
    $('confirmationBody').textContent = $('body').value;
    $('createSummary').textContent = '';
    render();
  }

  function cancelCreate() {
    if (state.busy) return;
    state.confirming = false;
    render();
  }

  async function createPullRequest() {
    if (!state.confirming || !canCreate()) return;
    const snapshot = state.comparison;
    const inspection = state.inspection;
    const epoch = currentEpoch();
    const attemptId = newAttemptId();
    state.uncertain = true;
    render();
    $('createSummary').textContent = 'Submitting once. If GitHub cannot confirm the result, inspect before deciding whether to try again. / 正在提交一次；若 GitHub 无法确认结果，请先检查，再决定是否重试。';
    await withBusy('Creating the pull request… / 正在创建 PR…', async () => {
      const result = await post('pull-requests/create', {
        repository: selectedRepo(),
        base: selectedBase(),
        source: selectedSource(),
        title: $('title').value,
        body: $('body').value,
        reviewers: [...state.selectedReviewers.keys()],
        confirmed: true,
        comparison_revision: snapshot.revision,
        inspection_revision: inspection.revision,
        attempt_id: attemptId,
      });
      if (epoch !== currentEpoch() || state.comparison !== snapshot) return;
      const created = result.created === true && result.pull_request;
      if (created) {
        state.uncertain = false;
        state.inspection = null;
        $('createSummary').textContent = 'Pull request created. Reviewer requests are reported separately below. / PR 已创建；审核人请求结果见下方。';
        showPullRequestLink(result.pull_request, $('createLink'));
        const reviewerResult = result.reviewers || {};
        $('reviewerOutcome').textContent = reviewerResult.requested === false
          ? 'No reviewer request was made. / 未请求审核人。'
          : reviewerResult.confirmed === false || reviewerResult.session_invalidated
            ? 'The PR exists, but one or more reviewer requests were not confirmed. Check the PR before taking further action. / PR 已存在，但部分审核人请求未确认；请检查 PR。'
            : 'Reviewer requests completed. / 审核人请求已完成。';
        if (reviewerResult.session_invalidated) {
          const summary = $('createSummary').textContent;
          const linkText = $('createLink').textContent;
          const linkHref = $('createLink').href;
          state.sessionState = 'signed_out';
          state.reauthReason = '';
          state.account = null;
          state.generation = Number.isInteger(state.generation) ? state.generation + 1 : 0;
          state.epoch += 1;
          clearRemoteState();
          $('createSummary').textContent = summary;
          $('createLink').textContent = linkText;
          $('createLink').href = linkHref;
          $('createLink').hidden = false;
          $('reviewerOutcome').textContent =
            'The PR was created, but GitHub rejected the reviewer request and signed you out. Sign in again before continuing. / PR 已创建，但 GitHub 拒绝审核人请求并使会话失效；继续前请重新登录。';
          announceSessionChange(state.generation);
          refreshSession().catch(() => {});
        }
      } else if (result.existing && result.existing.pull_request) {
        state.uncertain = false;
        state.inspection = null;
        $('createSummary').textContent = 'A matching PR appeared before creation; no new PR was made. / 创建前发现匹配 PR，未创建新 PR。';
        showPullRequestLink(result.existing.pull_request, $('createLink'));
      } else if (result.uncertain) {
        state.uncertain = true;
        state.inspection = null;
        $('createSummary').textContent = 'GitHub did not confirm the result. Inspect GitHub before deciding whether to retry; this page will not retry automatically. / GitHub 未确认结果。请先检查 GitHub；本页面不会自动重试。';
      } else {
        state.uncertain = true;
        state.inspection = null;
        $('createSummary').textContent = 'No confirmed creation result. Inspect again before deciding what to do next. / 创建结果未确认，请先重新检查。';
      }
      state.confirming = false;
      render();
    });
  }

  async function readLogs() {
    await withBusy('Loading sanitized activity… / 正在读取脱敏活动记录…', async () => {
      const result = await post('logs/read');
      const list = $('activityList');
      list.replaceChildren();
      for (const record of result.records || []) {
        const item = document.createElement('li');
        item.textContent = [
          record.timestamp,
          record.stage,
          record.outcome,
          record.category,
          Number.isInteger(record.duration_ms) ? `${record.duration_ms} ms` : '',
        ].filter(Boolean).join(' · ');
        list.append(item);
      }
      $('logPersistence').textContent = result.persistent
        ? 'Persistent sanitized logging is available. / 脱敏日志可持久保存。'
        : 'Persistent logging is unavailable. / 持久化日志当前不可用。';
    });
  }

  async function stopService() {
    if (!window.confirm('Stop the local service? The session will end and you must restart it to continue.\n\n停止本地服务？会话将结束，继续使用需重新启动。')) return;
    await withBusy('Stopping the local service… / 正在停止本地服务…', async () => {
      await post('service/stop', {confirm: true});
      state.account = null;
      state.csrf = null;
      state.stopped = true;
      state.ready = false;
      resetRemoteState();
      setStatus('The service is stopping. Restart it from the launcher to use the tool again. / 服务正在停止；请从启动器重新启动。');
      render();
    });
  }

  function setTab(name) {
    for (const tab of document.querySelectorAll('[data-tab]')) {
      const active = tab.dataset.tab === name;
      tab.setAttribute('aria-selected', String(active));
      tab.tabIndex = active ? 0 : -1;
    }
    for (const panel of document.querySelectorAll('[data-panel]')) {
      panel.hidden = panel.dataset.panel !== name;
    }
    if (name === 'activity' && state.ready && !state.stopped) readLogs().catch(showError);
  }

  if (sessionChannel) {
    sessionChannel.addEventListener('message', event => {
      const message = event.data;
      if (!message || typeof message !== 'object') return;
      if (message.type === 'session-changed' && Number.isInteger(message.generation)
          && (state.generation === null || message.generation > state.generation)) {
        state.pendingAuth = false;
        state.authSerial += 1;
        cancelPollWait();
        state.epoch += 1;
        state.generation = message.generation;
        state.sessionState = null;
        state.account = null;
        clearRemoteState();
        render();
        refreshSession().catch(showError);
      }
    });
  }

  $('retrySession').addEventListener('click', () => refreshSession().catch(showError));
  $('signin').addEventListener('click', () => beginSignIn().catch(showError));
  $('cancelSignin').addEventListener('click', cancelSignIn);
  $('signout').addEventListener('click', () => signOut().catch(showError));
  $('loadRepos').addEventListener('click', () => withBusy('Loading accessible repositories… / 正在加载可访问仓库…',
    () => loadRepositories(false)));
  $('moreRepos').addEventListener('click', () => withBusy('Loading more repositories… / 正在加载更多仓库…',
    () => loadRepositories(true)));
  $('repo').addEventListener('change', () => {
    const repository = selectedRepo();
    state.epoch += 1;
    state.branches = [];
    state.branchNext = null;
    state.comparison = null;
    state.inspection = null;
    state.uncertain = false;
    state.reviewers = [];
    state.reviewerNext = null;
    state.reviewerQuery = '';
    state.savedReviewerLogins = [...state.selectedReviewers.keys()];
    for (const [login, reviewer] of state.selectedReviewers) {
      state.selectedReviewers.set(login, {...reviewer, verified: false});
    }
    $('base').replaceChildren(new Option('Choose a base branch / 选择目标分支', ''));
    $('source').replaceChildren(new Option('Choose a source branch / 选择来源分支', ''));
    $('fileList').replaceChildren();
    $('patch').textContent = 'Choose a changed file to view its remote patch. / 选择变更文件以查看远程差异。';
    $('inspectionSummary').textContent = '';
    $('createSummary').textContent = '';
    $('inspectionLink').hidden = true;
    $('createLink').hidden = true;
    $('candidateList').replaceChildren();
    if (repository) {
      const savedPairMatches = repository === state.draft.repository;
      loadBranches(false,
        savedPairMatches ? state.draft.base_branch : '',
        savedPairMatches ? state.draft.source_branch : '').catch(showError);
    } else {
      $('branchPageStatus').textContent = '';
      render();
    }
  });
  $('moreBranches').addEventListener('click', () => withBusy('Loading more remote branches… / 正在加载更多远程分支…',
    () => loadBranches(true)));
  $('base').addEventListener('change', invalidateComparison);
  $('source').addEventListener('change', invalidateComparison);
  $('compare').addEventListener('click', () => compareBranches().catch(showError));
  $('searchReviewers').addEventListener('click', () => searchReviewers(false).catch(showError));
  $('moreReviewers').addEventListener('click', () => searchReviewers(true).catch(showError));
  $('reviewerQuery').addEventListener('input', render);
  $('repo').addEventListener('change', render);
  $('inspect').addEventListener('click', () => inspectPullRequest().catch(showError));
  $('create').addEventListener('click', () => reviewCreate());
  $('confirmCreate').addEventListener('click', () => createPullRequest().catch(showError));
  $('cancelCreate').addEventListener('click', () => cancelCreate());
  $('saveDraft').addEventListener('click', () => saveDraft().catch(showError));
  $('title').addEventListener('input', render);
  $('body').addEventListener('input', render);
  $('readLogs').addEventListener('click', () => readLogs().catch(showError));
  $('stopService').addEventListener('click', () => stopService().catch(showError));
  for (const tab of document.querySelectorAll('[data-tab]')) {
    tab.addEventListener('click', () => setTab(tab.dataset.tab));
    tab.addEventListener('keydown', event => {
      if (event.key === 'ArrowRight' || event.key === 'ArrowLeft') {
        const tabs = [...document.querySelectorAll('[data-tab]')];
        const direction = event.key === 'ArrowRight' ? 1 : -1;
        const next = tabs[(tabs.indexOf(tab) + direction + tabs.length) % tabs.length];
        next.focus();
        setTab(next.dataset.tab);
      }
    });
  }

  render();
  refreshSession().catch(showError);
})();
