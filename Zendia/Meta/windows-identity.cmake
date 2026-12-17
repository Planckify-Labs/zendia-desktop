# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

# Gives the engine's Windows programs (the Hub, WebContent and the other helpers) Zendia's icon and name, without
# changing an upstream file. Configure the engine for Windows with
#
#     -DCMAKE_PROJECT_ladybird_INCLUDE=<repository>/Zendia/Meta/windows-identity.cmake
#
# `zendia.py package windows` warns about any program that was built without it.

if (NOT WIN32)
    return()
endif()

get_filename_component(zendia_root "${CMAKE_CURRENT_LIST_DIR}/.." ABSOLUTE)
file(STRINGS "${zendia_root}/Cargo.toml" zendia_version_line REGEX "^version = " LIMIT_COUNT 1)
string(REGEX MATCH "[0-9]+\\.[0-9]+\\.[0-9]+" zendia_version "${zendia_version_line}")
string(REPLACE "." "," zendia_version_commas "${zendia_version}")

set(zendia_resource_script "${CMAKE_BINARY_DIR}/zendia-identity.rc")
set(zendia_resources "${CMAKE_BINARY_DIR}/zendia-identity.res")
file(CONFIGURE OUTPUT "${zendia_resource_script}" @ONLY CONTENT [==[
1 ICON "@zendia_root@/Base/res/brand/zendia.ico"
1 VERSIONINFO
FILEVERSION @zendia_version_commas@,0
PRODUCTVERSION @zendia_version_commas@,0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "Zendia"
      VALUE "FileDescription", "Zendia"
      VALUE "FileVersion", "@zendia_version@.0"
      VALUE "ProductName", "Zendia"
      VALUE "ProductVersion", "@zendia_version@.0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
]==])
execute_process(
    COMMAND "${CMAKE_RC_COMPILER}" /fo "${zendia_resources}" "${zendia_resource_script}"
    COMMAND_ERROR_IS_FATAL ANY
)
add_link_options("$<$<STREQUAL:$<TARGET_PROPERTY:TYPE>,EXECUTABLE>:${zendia_resources}>")
