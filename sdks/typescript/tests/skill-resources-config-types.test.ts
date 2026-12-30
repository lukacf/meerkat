import type { MeerkatClient } from "../src/index.js";

type ListedSkill = Awaited<ReturnType<MeerkatClient["listSkills"]>>[number];

// A listed skill's key names the skill in a `skills.resources` declaration
// as it is. It is the wire form (`source_uuid`, `skill_name`), which the
// config methods write unchanged; the camelCase `SkillKey` that `skillRefs`
// and `preloadSkills` take is another type.
export async function declareSharedDocument(
  client: MeerkatClient,
  alpha: ListedSkill,
  beta: ListedSkill,
): Promise<number> {
  const named: { source_uuid: string; skill_name: string }[] = [alpha.key, beta.key];
  const written = await client.patchConfig(
    {
      skills: {
        resources: {
          skills: [alpha.key],
          shared_documents: [
            { plugin_root: "/opt/plugins/team", document: "docs/conventions.md", skills: named },
          ],
        },
      },
    },
    { expectedGeneration: 4 },
  );
  // The written config comes back untyped: a caller narrows what it reads.
  const config: unknown = written.config;
  // @ts-expect-error The config body is `unknown`, not a typed settings object.
  void written.config.skills;
  // @ts-expect-error A listed key has no camelCase members.
  void alpha.key.skillName;
  void config;
  return written.generation;
}
