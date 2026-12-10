/**
 * Manual OpenAPI-style types for the price card endpoints.
 * Prices are stored in micro-USD per million tokens.
 */

export interface paths {
  "/api/prices": {
    /** Daftar kartu harga (opsional difilter per provider/model) */
    get: operations["listPrices"];
    /** Simpan atau perbarui satu versi harga */
    put: operations["putPrice"];
    /** Hapus satu versi harga */
    delete: operations["deletePrice"];
  };
}

export type webhooks = Record<string, never>;

export interface components {
  schemas: {
    ErrorBody: {
      error: {
        message: string;
        type: string;
        code: string;
      };
    };
    PriceEntry: {
      provider_id: string;
      model_id: string;
      input_micro_per_mtok: number;
      output_micro_per_mtok: number;
      cached_input_micro_per_mtok?: number | null;
      reasoning_micro_per_mtok?: number | null;
      effective_from: string;
    };
    PriceInput: {
      provider_id: string;
      model_id: string;
      effective_from: string;
      input_micro_per_mtok: number;
      output_micro_per_mtok: number;
      cached_input_micro_per_mtok?: number | null;
      reasoning_micro_per_mtok?: number | null;
    };
  };
  responses: {
    /** @description Input/parameter tidak valid. */
    Error400: {
      content: {
        "application/json": components["schemas"]["ErrorBody"];
      };
    };
    /** @description Provider atau versi harga tidak ditemukan. */
    NotFound: {
      content: {
        "application/json": components["schemas"]["ErrorBody"];
      };
    };
  };
  parameters: never;
  requestBodies: never;
  headers: never;
  pathItems: never;
}

export type $defs = Record<string, never>;

export type external = Record<string, never>;

export interface operations {
  /** Daftar kartu harga (opsional difilter per provider/model) */
  listPrices: {
    parameters: {
      query?: {
        provider_id?: string;
        model_id?: string;
      };
    };
    responses: {
      /** @description Daftar kartu harga. */
      200: {
        content: {
          "application/json": {
            data: components["schemas"]["PriceEntry"][];
          };
        };
      };
    };
  };
  /** Simpan atau perbarui satu versi harga */
  putPrice: {
    requestBody: {
      content: {
        "application/json": components["schemas"]["PriceInput"];
      };
    };
    responses: {
      /** @description Kartu harga tersimpan. */
      200: {
        content: {
          "application/json": {
            data: components["schemas"]["PriceEntry"];
          };
        };
      };
      400: components["responses"]["Error400"];
      404: components["responses"]["NotFound"];
    };
  };
  /** Hapus satu versi harga */
  deletePrice: {
    parameters: {
      query: {
        provider_id: string;
        model_id: string;
        effective_from: string;
      };
    };
    responses: {
      /** @description Versi harga terhapus. */
      200: {
        content: {
          "application/json": {
            deleted: boolean;
          };
        };
      };
      400: components["responses"]["Error400"];
      404: components["responses"]["NotFound"];
    };
  };
}
