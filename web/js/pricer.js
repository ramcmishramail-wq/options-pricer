/** An input that the library refused. The message says why. */
export class PricingError extends Error {}

/**
 * The library, once `loadPricer` is done. Each function in web/src/lib.rs becomes one
 * that takes numbers and returns an array, or throws a PricingError.
 */
export let pricer;

/** Loads the WebAssembly build. */
export async function loadPricer(bytes) {
  const { instance } = await WebAssembly.instantiate(bytes);
  const { memory, input_ptr, output_ptr, error_ptr, error_len, ...functions } =
    instance.exports;

  const call =
    (f) =>
    (...numbers) => {
      const count = f(...numbers);
      if (count < 0) {
        const message = new Uint8Array(memory.buffer, error_ptr(), error_len());
        throw new PricingError(new TextDecoder().decode(message));
      }
      return Array.from(new Float64Array(memory.buffer, output_ptr(), count));
    };

  pricer = Object.fromEntries(
    Object.entries(functions)
      .filter(([, f]) => typeof f === "function")
      .map(([name, f]) => [name, call(f)]),
  );
  // Text for the functions that read quotes or positions.
  pricer.write_text = (text) => {
    const encoded = new TextEncoder().encode(text);
    const start = input_ptr(encoded.length);
    new Uint8Array(memory.buffer, start, encoded.length).set(encoded);
  };
  return pricer;
}

/** The library's reason for refusing an input. Any other error is a bug. */
export function refusal(error) {
  if (error instanceof PricingError) return error.message;
  throw error;
}
/** What a calculation gives, or null and the reason why it gives nothing. */
export function attempt(calculate) {
  try {
    return [calculate(), ""];
  } catch (error) {
    return [null, refusal(error)];
  }
}
/** Splits a flat array into rows. */
export function rows(values, width) {
  const out = [];
  for (let i = 0; i < values.length; i += width) out.push(values.slice(i, i + width));
  return out;
}
