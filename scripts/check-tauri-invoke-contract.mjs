#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import ts from "typescript";

const repoRoot = process.cwd();
const options = parseCliOptions(process.argv.slice(2));
const rustFiles = options.rustFile
  ? [path.resolve(repoRoot, options.rustFile)]
  : listFiles(
      path.resolve(repoRoot, options.rustDir ?? "src-tauri/src"),
      /\.rs$/,
    );
const frontendFiles =
  options.frontendFiles.length > 0
    ? options.frontendFiles.map((file) => path.resolve(repoRoot, file))
    : listFiles(
        path.resolve(repoRoot, options.frontendDir ?? "src"),
        /\.(ts|tsx)$/,
      );

const rustContract = parseRustContract(rustFiles);
const invocations = collectInvocations(frontendFiles);
const errors = [...rustContract.parseErrors];

for (const [command, usages] of invocations) {
  if (!rustContract.registeredCommands.has(command)) {
    for (const usage of usages) {
      errors.push(
        `${usage.file}:${usage.line}:${usage.column} invoke("${command}") is not registered in tauri::generate_handler!`,
      );
    }
    continue;
  }

  const commandSpec = rustContract.commands.get(command);
  if (!commandSpec || !commandSpec.requiresReq) {
    continue;
  }

  const allowedFields = commandSpec.reqType
    ? (rustContract.structs.get(commandSpec.reqType) ?? null)
    : null;

  for (const usage of usages) {
    if (!usage.hasReqObject) {
      errors.push(
        `${usage.file}:${usage.line}:${usage.column} invoke("${command}") must pass args as { req: ... }`,
      );
      continue;
    }

    if (usage.reqProps && allowedFields) {
      for (const prop of usage.reqProps) {
        if (!allowedFields.has(prop.name)) {
          const expected =
            allowedFields.size > 0
              ? [...allowedFields].sort().join(", ")
              : "<empty>";
          errors.push(
            `${usage.file}:${prop.line}:${prop.column} invoke("${command}") req property "${prop.name}" does not exist on ${commandSpec.reqType} (expected: ${expected})`,
          );
        }
      }
    }
  }
}

if (errors.length > 0) {
  console.error("Tauri invoke contract mismatch detected:");
  for (const error of errors) {
    console.error(`- ${error}`);
  }
  process.exit(1);
}

const reqCommandCount = [...rustContract.commands.values()].filter(
  (spec) => spec.requiresReq,
).length;

console.log(
  `Tauri invoke contract check passed (${rustContract.registeredCommands.size} registered command(s), ${reqCommandCount} req command(s), ${countInvocations(invocations)} invoke call(s))`,
);

function parseCliOptions(args) {
  let rustFile = null;
  let rustDir = null;
  let frontendDir = null;
  const frontendFilesList = [];
  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i];
    if (arg === "--rust-file" && i + 1 < args.length) {
      rustFile = args[i + 1];
      i += 1;
    } else if (arg === "--rust-dir" && i + 1 < args.length) {
      rustDir = args[i + 1];
      i += 1;
    } else if (arg === "--frontend-dir" && i + 1 < args.length) {
      frontendDir = args[i + 1];
      i += 1;
    } else if (arg === "--frontend-file" && i + 1 < args.length) {
      frontendFilesList.push(args[i + 1]);
      i += 1;
    }
  }
  return {
    rustFile,
    rustDir,
    frontendDir,
    frontendFiles: frontendFilesList,
  };
}

function listFiles(dir, pattern) {
  const files = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const fullPath = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      files.push(...listFiles(fullPath, pattern));
      continue;
    }
    if (entry.isFile() && pattern.test(entry.name)) {
      files.push(fullPath);
    }
  }
  return files;
}

function stripRustComments(text) {
  return text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/.*$/gm, "");
}

function toCamelCase(identifier) {
  return identifier.replace(/_([a-z0-9])/g, (_, ch) => ch.toUpperCase());
}

function parseRustContract(filePaths) {
  const src = filePaths
    .map((filePath) => stripRustComments(fs.readFileSync(filePath, "utf8")))
    .join("\n");
  const parseErrors = [];

  const registeredCommands = new Set();
  const handlerMatch = src.match(/tauri::generate_handler!\s*\[([\s\S]*?)\]/);
  if (!handlerMatch) {
    parseErrors.push("missing tauri::generate_handler![...]");
  } else {
    for (const entry of handlerMatch[1].split(",")) {
      const cleaned = entry.trim();
      if (!cleaned) {
        continue;
      }
      const name = cleaned.split("::").pop().trim();
      if (name) {
        registeredCommands.add(name);
      }
    }
  }

  const commands = new Map();
  const commandRegex =
    /#\[tauri::command\]\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(([\s\S]*?)\)\s*(?:->[\s\S]*?)?\{/g;
  for (const match of src.matchAll(commandRegex)) {
    const commandName = match[1];
    const paramsText = match[2];
    const reqMatch = paramsText.match(/\breq\s*:\s*([A-Za-z_][A-Za-z0-9_]*)\b/);
    commands.set(commandName, {
      requiresReq: /\breq\s*:/.test(paramsText),
      reqType: reqMatch ? reqMatch[1] : null,
    });
  }

  const structs = new Map();
  const structRegex =
    /((?:\s*#\[[^\]]*\]\s*)*)(?:pub(?:\([^)]*\))?\s+)?struct\s+([A-Za-z_][A-Za-z0-9_]*)\s*\{([\s\S]*?)\}/g;
  for (const command of registeredCommands) {
    if (!commands.has(command)) {
      parseErrors.push(`registered command ${command} has no definition`);
    }
  }
  for (const match of src.matchAll(structRegex)) {
    const attrsText = match[1] ?? "";
    const structName = match[2];
    const bodyText = match[3] ?? "";
    const renameAllMatch = attrsText.match(/rename_all\s*=\s*"([^"]+)"/);
    const renameAll = renameAllMatch ? renameAllMatch[1] : null;
    const fields = parseStructFields(bodyText, renameAll);
    structs.set(structName, fields);
  }

  return {
    registeredCommands,
    commands,
    structs,
    parseErrors,
  };
}

function parseStructFields(bodyText, renameAll) {
  const fields = new Set();
  for (const rawEntry of splitTopLevelComma(bodyText)) {
    const entry = rawEntry.trim();
    if (!entry) {
      continue;
    }
    let explicitRename = null;
    for (const attrMatch of entry.matchAll(/#\[([^\]]*)\]/g)) {
      const attrBody = attrMatch[1];
      if (!attrBody.trim().startsWith("serde")) {
        continue;
      }
      const renameMatch = attrBody.match(/(?:^|[(,\s])rename\s*=\s*"([^"]+)"/);
      if (renameMatch) {
        explicitRename = renameMatch[1];
      }
    }
    const withoutAttrs = entry.replace(/#\[[^\]]*\]/g, "").trim();
    const fieldMatch = withoutAttrs.match(
      /^(?:pub(?:\([^)]*\))?\s+)?(?:r#)?([A-Za-z_][A-Za-z0-9_]*)\s*:/,
    );
    if (!fieldMatch) {
      continue;
    }
    const rawName = fieldMatch[1];
    let serializedName = rawName;
    if (explicitRename) {
      serializedName = explicitRename;
    } else if (renameAll === "camelCase") {
      serializedName = toCamelCase(rawName);
    }
    fields.add(serializedName);
  }
  return fields;
}

function splitTopLevelComma(text) {
  const parts = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i];
    if (ch === "<" || ch === "(" || ch === "[") {
      depth += 1;
    } else if (ch === ">" || ch === ")" || ch === "]") {
      depth = Math.max(0, depth - 1);
    } else if (ch === "," && depth === 0) {
      parts.push(text.slice(start, i));
      start = i + 1;
    }
  }
  parts.push(text.slice(start));
  return parts;
}

function collectLocalObjectHelpers(sourceFile) {
  const helpers = new Map();
  for (const statement of sourceFile.statements) {
    if (
      ts.isFunctionDeclaration(statement) &&
      statement.name &&
      statement.body
    ) {
      for (const bodyStmt of statement.body.statements) {
        if (
          ts.isReturnStatement(bodyStmt) &&
          bodyStmt.expression &&
          ts.isObjectLiteralExpression(bodyStmt.expression)
        ) {
          helpers.set(statement.name.text, bodyStmt.expression);
        }
      }
    } else if (ts.isVariableStatement(statement)) {
      for (const decl of statement.declarationList.declarations) {
        if (
          ts.isIdentifier(decl.name) &&
          decl.initializer &&
          ts.isArrowFunction(decl.initializer)
        ) {
          const body = decl.initializer.body;
          const unwrapped = ts.isParenthesizedExpression(body)
            ? body.expression
            : body;
          if (ts.isObjectLiteralExpression(unwrapped)) {
            helpers.set(decl.name.text, unwrapped);
          }
        }
      }
    }
  }
  return helpers;
}

function extractObjectLiteralProps(objectLiteral, sourceFile) {
  const props = [];
  for (const prop of objectLiteral.properties) {
    if (
      !ts.isPropertyAssignment(prop) &&
      !ts.isShorthandPropertyAssignment(prop)
    ) {
      continue;
    }
    const name = getPropName(prop.name);
    if (!name) {
      continue;
    }
    const pos = sourceFile.getLineAndCharacterOfPosition(
      prop.getStart(sourceFile),
    );
    props.push({
      name,
      line: pos.line + 1,
      column: pos.character + 1,
    });
  }
  return props;
}

function collectInvocations(files) {
  const result = new Map();
  for (const file of files) {
    const sourceText = fs.readFileSync(file, "utf8");
    const sourceFile = ts.createSourceFile(
      file,
      sourceText,
      ts.ScriptTarget.Latest,
      true,
    );
    const localHelpers = collectLocalObjectHelpers(sourceFile);

    visit(sourceFile, (node) => {
      if (!ts.isCallExpression(node)) {
        return;
      }
      if (
        !ts.isIdentifier(node.expression) ||
        node.expression.text !== "invoke"
      ) {
        return;
      }
      if (node.arguments.length === 0) {
        return;
      }
      const commandArg = node.arguments[0];
      if (
        !ts.isStringLiteral(commandArg) &&
        !ts.isNoSubstitutionTemplateLiteral(commandArg)
      ) {
        return;
      }

      const commandName = commandArg.text;
      const secondArg = node.arguments[1];
      let hasReqObject = false;
      let reqProps = null;
      if (secondArg && ts.isObjectLiteralExpression(secondArg)) {
        for (const property of secondArg.properties) {
          if (
            !ts.isPropertyAssignment(property) &&
            !ts.isShorthandPropertyAssignment(property)
          ) {
            continue;
          }
          const name = getPropName(property.name);
          if (name !== "req") {
            continue;
          }
          hasReqObject = true;
          if (ts.isPropertyAssignment(property)) {
            if (ts.isObjectLiteralExpression(property.initializer)) {
              reqProps = extractObjectLiteralProps(
                property.initializer,
                sourceFile,
              );
            } else if (
              ts.isCallExpression(property.initializer) &&
              ts.isIdentifier(property.initializer.expression)
            ) {
              const helperObj = localHelpers.get(
                property.initializer.expression.text,
              );
              if (helperObj) {
                reqProps = extractObjectLiteralProps(helperObj, sourceFile);
              }
            }
          }
        }
      }

      const pos = sourceFile.getLineAndCharacterOfPosition(
        node.getStart(sourceFile),
      );
      const usage = {
        file: path.relative(repoRoot, file),
        line: pos.line + 1,
        column: pos.character + 1,
        hasReqObject,
        reqProps,
      };
      const usages = result.get(commandName) ?? [];
      usages.push(usage);
      result.set(commandName, usages);
    });
  }
  return result;
}

function getPropName(nameNode) {
  if (!nameNode) {
    return "";
  }
  if (ts.isIdentifier(nameNode)) {
    return nameNode.text;
  }
  if (
    ts.isStringLiteral(nameNode) ||
    ts.isNoSubstitutionTemplateLiteral(nameNode)
  ) {
    return nameNode.text;
  }
  return "";
}

function visit(node, fn) {
  fn(node);
  ts.forEachChild(node, (child) => visit(child, fn));
}

function countInvocations(map) {
  let count = 0;
  for (const values of map.values()) {
    count += values.length;
  }
  return count;
}
