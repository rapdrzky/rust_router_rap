import type { PageId } from './public-api';

export type RoutePage = PageId | 'login' | 'keycheck';

const PUBLIC_PAGES: readonly PageId[] = ['home', 'bansos', 'status', 'logs'];

export function normalizePath(pathname: string): string {
  return pathname.replace(/\/+$/, '') || '/';
}

export function routeFromPath(pathname: string): RoutePage | null {
  switch (normalizePath(pathname)) {
    case '/':
      return 'home';
    case '/bansos':
      return 'bansos';
    case '/status':
      return 'status';
    case '/logs':
      return 'logs';
    case '/signin':
      return 'login';
    case '/checkapikey':
      return 'keycheck';
    default:
      return null;
  }
}

export function isPublicPage(page: RoutePage): page is PageId {
  return PUBLIC_PAGES.includes(page as PageId);
}
