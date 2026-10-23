local defined_architectures <const> = { "aarch64", "x86_64"  }

local defined_options <const> = {
    buildtype = { "debug", "release" }
}

local valid_architecture = false
for _, defined_architecture in ipairs(defined_architectures) do
    if defined_architecture == chariot.target_arch then
        valid_architecture = true
    end
end
if not valid_architecture then
    error("Invalid architecture `" .. chariot.target_arch .. "`")
end

for opt in pairs(defined_options) do
    assert(chariot.options[opt] ~= nil, ("Missing option `%s`"):format(opt))
end

for key, value in pairs(chariot.options) do
    local defs = defined_options[key]
    assert(defs, ("Passed unknown option `%s`"):format(key))

    local valid_set, valid_list = {}, {}
    local function add_valid(opts)
        for _, v in ipairs(opts or {}) do
            valid_set[v] = true
            table.insert(valid_list, v)
        end
    end

    add_valid(defs)
    add_valid(defs[chariot.target_arch])

    if not valid_set[value] then
        error(("Option `%s` passed invalid value `%s`. Valid values are: %s")
            :format(key, tostring(value), table.concat(valid_list, ",")))
    end
end

function GetOption(option)
    assert(defined_options[option], ("Unknown option `%s`"):format(option))
    return chariot.options[option]
end

local tool_modules = {}

function RequireTool(tool)
    if not tool_modules[tool] then
        error("Unknown tool `" .. tool .. "`")
    end

    return require("recipes.tools." .. tool)
end

local function get_module_name(entry)
    if entry.is_dir then
        return entry.filename
    end

    if entry.filename:ends_with(".lua") then
        return string.sub(entry.filename, 1, -5)
    end

    return nil
end

for _, entry in ipairs(chariot.list_dir("recipes/tools")) do
    local mod = get_module_name(entry)
    if mod then
        tool_modules[mod] = true
    end
end

for _, entry in ipairs(chariot.list_dir("recipes/packages")) do
    local mod = get_module_name(entry)
    if mod ~= nil then
        require("recipes.packages." .. mod)
    end
end
