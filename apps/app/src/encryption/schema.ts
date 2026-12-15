import * as v from 'valibot';

const keySchema = v.looseObject({
  armored: v.string(),
  fingerprint: v.string(),
  emails: v.array(v.string()),
  userIds: v.array(v.string()),
  createdAt: v.number(),
  // Keys saved before it existed.
  postQuantum: v.optional(v.boolean(), false),
});

// A removed key stays as an entry with no key, so the removal outlives older copies on other devices.
export const ownKeysSchema = v.record(
  v.string(),
  v.looseObject({ account: v.string(), updatedAt: v.number(), key: v.nullable(keySchema) }),
);
export type OwnKeys = v.InferOutput<typeof ownKeysSchema>;
