import type { paths } from './api/auth';
import type { paths as keysPaths, components as keysComponents } from './api/keys';
import type { paths as providersPaths, components as providersComponents } from './api/providers';
import type { paths as pmPaths } from './api/provider_models';
import type { paths as catPaths } from './api/catalog';
import type { paths as oaPaths } from './api/oauth';
import type { paths as miscPaths } from './api/misc';
import type { paths as pricesPaths, components as pricesComponents } from './api/prices';
import { DASHBOARD_LOGIN_REQUIRED } from './codes.ts';
// fetch wrapper with gateway 403 semantics + response unwrapping.
interface ApiErrorBody {
  error?: { message?: string; code?: string } | string;
}

function readError(body: unknown): { message?: string; code?: string } {
  if (!body || typeof body !== 'object') return {};
  const b = body as ApiErrorBody;
  if (!b.error) return {};
  if (typeof b.error === 'string') return { message: b.error };
  return { message: b.error.message, code: b.error.code };
}

export async function requestRaw(input: string | Request, init?: RequestInit): Promise<Response> {
  const resp = await fetch(input, init);
  if (resp.status === 403) {
    let body: unknown = null;
    try {
      body = await resp.clone().json();
    } catch {
      /* ignore */
    }
    const err = readError(body);
    if (err.code === DASHBOARD_LOGIN_REQUIRED) {
      const win = window as unknown as { __rapLoginRedirecting?: boolean };
      if (!win.__rapLoginRedirecting) {
        win.__rapLoginRedirecting = true;
        location.href = '/signin';
      }
    }
  }
  if (!resp.ok) {
    let body: unknown = null;
    try {
      body = await resp.clone().json();
    } catch {
      /* ignore */
    }
    const err = readError(body);
    throw new Error(err.message ?? `HTTP ${resp.status}`);
  }
  return resp;
}

export async function request(input: string | Request, init?: RequestInit): Promise<unknown> {
  const resp = await requestRaw(input, init);
  return resp.json();
}

export function unwrap(resp: unknown): unknown {
  if (resp && typeof resp === 'object' && 'data' in resp) {
    return resp.data;
  }
  return resp;
}

type ReqBody<Op> = Op extends { requestBody: { content: Record<string, unknown> } }
  ? Op['requestBody']['content']['application/json']
  : never;

type SuccessJson<Op> = Op extends {
  responses: { 200: { content: { 'application/json': infer J } } };
}
  ? J
  : Op extends { responses: { 201: { content: { 'application/json': infer J } } } }
  ? J
  : undefined;

export async function apiCall<
  P extends keyof paths,
  M extends Extract<keyof paths[P], string>,
>(method: M, path: P, body?: ReqBody<paths[P][M]>): Promise<SuccessJson<paths[P][M]>> {
  const init: RequestInit =
    body === undefined
      ? { method }
      : { method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) };
  const resp = await requestRaw(path, init);
  const text = await resp.text();
  return (text.length ? JSON.parse(text) : undefined) as SuccessJson<paths[P][M]>;
}

async function typedGet<T>(path: string): Promise<T> {
  const resp = await requestRaw(path, { method: 'GET' });
  const text = await resp.text();
  return (text.length ? JSON.parse(text) : undefined) as T;
}

async function typedPost<T>(path: string, body: unknown, signal?: AbortSignal): Promise<T> {
  const resp = await requestRaw(path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
    ...(signal ? { signal } : {}),
  });
  const text = await resp.text();
  return (text.length ? JSON.parse(text) : undefined) as T;
}

async function typedPut<T>(path: string, body: unknown): Promise<T> {
  const resp = await requestRaw(path, {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  });
  const text = await resp.text();
  return (text.length ? JSON.parse(text) : undefined) as T;
}

async function typedDelete<T>(path: string): Promise<T> {
  const resp = await requestRaw(path, { method: 'DELETE' });
  const text = await resp.text();
  return (text.length ? JSON.parse(text) : undefined) as T;
}

export const auth = {
  me: () => apiCall('get', '/api/session/me'),
};

export const apiKeys = {
  list: (limit?: number, offset?: number) => {
    const params = new URLSearchParams();
    if (limit != null) params.set('limit', String(limit));
    if (offset != null) params.set('offset', String(offset));
    const query = params.toString();
    return typedGet<SuccessJson<keysPaths['/api/keys']['get']>>(
      '/api/keys' + (query ? '?' + query : ''),
    );
  },
  create: (input: keysComponents['schemas']['ApiKeyInput']) =>
    typedPost<SuccessJson<keysPaths['/api/keys']['post']>>('/api/keys', input),
  defaults: () =>
    typedGet<SuccessJson<keysPaths['/api/keys/defaults']['get']>>('/api/keys/defaults'),
  putDefaults: (input: keysComponents['schemas']['KeyDefaults']) =>
    typedPut<SuccessJson<keysPaths['/api/keys/defaults']['put']>>('/api/keys/defaults', input),
  update: (id: string, input: keysComponents['schemas']['ApiKeyUpdateInput']) =>
    typedPut<SuccessJson<keysPaths['/api/keys/{id}']['put']>>(`/api/keys/${id}`, input),
  remove: (id: string) =>
    typedDelete<SuccessJson<keysPaths['/api/keys/{id}']['delete']>>(`/api/keys/${id}`),
  check: (id: string) =>
    typedPost<SuccessJson<keysPaths['/api/keys/{id}/check']['post']>>(`/api/keys/${id}/check`, {}),
  reveal: (id: string) =>
    typedPost<SuccessJson<keysPaths['/api/keys/{id}/reveal']['post']>>(`/api/keys/${id}/reveal`, {}),
  regenerate: (id: string) =>
    typedPost<SuccessJson<keysPaths['/api/keys/{id}/regenerate']['post']>>(
      `/api/keys/${id}/regenerate`,
      {},
    ),
};

export const providers = {
  list: () => typedGet<SuccessJson<providersPaths['/api/providers']['get']>>('/api/providers'),
  health: () =>
    typedGet<SuccessJson<providersPaths['/api/providers/health']['get']>>('/api/providers/health'),
  exportData: () =>
    typedGet<SuccessJson<providersPaths['/api/providers/export']['get']>>('/api/providers/export'),
  importData: (data: providersComponents['schemas']['ProviderExport'][]) =>
    typedPost<SuccessJson<providersPaths['/api/providers/import']['post']>>(
      '/api/providers/import',
      { data },
    ),
  preflight: (input: providersComponents['schemas']['PreflightInput'], signal?: AbortSignal) =>
    typedPost<SuccessJson<providersPaths['/api/providers/test']['post']>>('/api/providers/test', input, signal),
  test: (id: string) =>
    typedPost<SuccessJson<providersPaths['/api/providers/{id}/test']['post']>>(
      `/api/providers/${id}/test`,
      {},
    ),
  breakers: () =>
    typedGet<SuccessJson<providersPaths['/api/providers/breakers']['get']>>(
      '/api/providers/breakers',
    ),
};

export const providerModels = {
  list: (providerId: string) =>
    typedGet<SuccessJson<pmPaths['/api/providers/{providerId}/models/list']['get']>>(
      `/api/providers/${providerId}/models/list`,
    ),
  bulk: (providerId: string, action: string) =>
    typedPost<SuccessJson<pmPaths['/api/providers/{providerId}/models/bulk']['post']>>(
      `/api/providers/${providerId}/models/bulk`,
      { action },
    ),
  test: (providerId: string, modelId: string, signal?: AbortSignal) =>
    typedPost<SuccessJson<pmPaths['/api/providers/{providerId}/models/{modelId}/test']['post']>>(
      `/api/providers/${providerId}/models/${encodeURIComponent(modelId)}/test`,
      {},
      signal,
    ),
  addKey: (providerId: string, input: { api_key?: string; keys?: string[]; label?: string }) =>
    typedPost<SuccessJson<pmPaths['/api/providers/{providerId}/keys']['post']>>(
      `/api/providers/${providerId}/keys`,
      input,
    ),
};

export const catalog = {
  addModel: (providerId: string, input: { model_id: string; display_name?: string }) =>
    typedPost<SuccessJson<catPaths['/api/catalog/provider/{providerId}/model']['post']>>(
      `/api/catalog/provider/${providerId}/model`,
      input,
    ),
  update: (providerId: string, input: { model_id: string; alias?: string; system_prompt?: string; response_footer?: string; modality?: string }) =>
    typedPut<SuccessJson<catPaths['/api/catalog/provider/{providerId}']['put']>>(
      `/api/catalog/provider/${providerId}`,
      input,
    ),
  clone: (providerId: string, input: { source_model_id: string; name: string; display_name?: string; system_prompt?: string }) =>
    typedPost<SuccessJson<catPaths['/api/catalog/provider/{providerId}/clone']['post']>>(
      `/api/catalog/provider/${providerId}/clone`,
      input,
    ),
  removeModel: (providerId: string, modelId: string) =>
    typedDelete<SuccessJson<catPaths['/api/catalog/provider/{providerId}/model/{modelId}']['delete']>>(
      `/api/catalog/provider/${providerId}/model/${encodeURIComponent(modelId)}`,
    ),
  setEnabled: (providerId: string, input: { model_id: string; enabled: boolean }) =>
    typedPut<SuccessJson<catPaths['/api/catalog/provider/{providerId}/enabled']['put']>>(
      `/api/catalog/provider/${providerId}/enabled`,
      input,
    ),
  reset: (providerId: string, input: { model_id?: string; alias?: boolean; system_prompt?: boolean; response_footer?: boolean }) =>
    typedPut<SuccessJson<catPaths['/api/catalog/provider/{providerId}/reset']['put']>>(
      `/api/catalog/provider/${providerId}/reset`,
      input,
    ),
};

export const oauth = {
  providers: () => typedGet<SuccessJson<oaPaths['/api/oauth/providers']['get']>>('/api/oauth/providers'),
  connect: (provider: string) =>
    typedPost<SuccessJson<oaPaths['/api/oauth/{provider}/connect']['post']>>(`/api/oauth/${provider}/connect`, {}),
  getSecret: (provider: string) =>
    typedGet<SuccessJson<oaPaths['/api/oauth/{provider}/secret']['get']>>(`/api/oauth/${provider}/secret`),
  setSecret: (provider: string, secret: string) =>
    typedPut<SuccessJson<oaPaths['/api/oauth/{provider}/secret']['put']>>(`/api/oauth/${provider}/secret`, { secret }),
  disconnect: (provider: string) =>
    typedDelete<SuccessJson<oaPaths['/api/oauth/{provider}']['delete']>>(`/api/oauth/${provider}`),
  disconnectConnection: (provider: string, id: string | number) =>
    typedDelete<SuccessJson<oaPaths['/api/oauth/{provider}/connection/{id}']['delete']>>(
      `/api/oauth/${provider}/connection/${id}`,
    ),
  models: (provider: string) =>
    typedGet<SuccessJson<oaPaths['/api/oauth/{provider}/models']['get']>>(`/api/oauth/${provider}/models`),
  addModel: (provider: string, input: { model_id: string; display_name?: string }) =>
    typedPost<SuccessJson<oaPaths['/api/oauth/{provider}/models']['post']>>(`/api/oauth/${provider}/models`, input),
  setModelEnabled: (provider: string, mid: string, enabled: boolean) =>
    typedPut<SuccessJson<oaPaths['/api/oauth/{provider}/models/{mid}']['put']>>(
      `/api/oauth/${provider}/models/${encodeURIComponent(mid)}`,
      { enabled },
    ),
  deleteModel: (provider: string, mid: string) =>
    typedDelete<SuccessJson<oaPaths['/api/oauth/{provider}/models/{mid}']['delete']>>(
      `/api/oauth/${provider}/models/${encodeURIComponent(mid)}`,
    ),
  bulkModels: (provider: string, action: string) =>
    typedPut<SuccessJson<oaPaths['/api/oauth/{provider}/models/bulk']['put']>>(
      `/api/oauth/${provider}/models/bulk`,
      { action },
    ),
  testProvider: (provider: string) =>
    typedPost<SuccessJson<oaPaths['/api/oauth/{provider}/test']['post']>>(`/api/oauth/${provider}/test`, {}),
  testModel: (provider: string, mid: string) =>
    typedPost<SuccessJson<oaPaths['/api/oauth/{provider}/models/{mid}/test']['post']>>(
      `/api/oauth/${provider}/models/${encodeURIComponent(mid)}/test`,
      {},
    ),
};

export const misc = {
  breakdown: (period = 'weekly', kind = 'provider') =>
    typedGet<SuccessJson<miscPaths['/api/stats/breakdown']['get']>>(
      `/api/stats/breakdown?period=${period}&kind=${kind}`,
    ),
  assignProviders: (providerIds: string[], proxyId: string | null) =>
    typedPost<SuccessJson<miscPaths['/api/proxies/assign']['post']>>('/api/proxies/assign', {
      provider_ids: providerIds,
      proxy_id: proxyId,
    }),
};

export const prices = {
  list: (providerId?: string, modelId?: string) => {
    const params = new URLSearchParams();
    if (providerId) params.set('provider_id', providerId);
    if (modelId) params.set('model_id', modelId);
    const query = params.toString();
    return typedGet<SuccessJson<pricesPaths['/api/prices']['get']>>(
      '/api/prices' + (query ? '?' + query : ''),
    );
  },
  save: (input: pricesComponents['schemas']['PriceInput']) =>
    typedPut<SuccessJson<pricesPaths['/api/prices']['put']>>('/api/prices', input),
  remove: (providerId: string, modelId: string, effectiveFrom: string) => {
    const params = new URLSearchParams({
      provider_id: providerId,
      model_id: modelId,
      effective_from: effectiveFrom,
    });
    return typedDelete<SuccessJson<pricesPaths['/api/prices']['delete']>>(
      '/api/prices?' + params.toString(),
    );
  },
};
