# Upstream's build asks for Qt 6.10 whenever it makes programs for a desktop, and Ubuntu 22.04 has 6.2. Zendia draws
# its own window and no program built here links to Qt, so an empty package answers. The portability check of the
# package stops on a program that needs a Qt library all the same.
set(Qt6_FOUND TRUE)
set(Qt6_VERSION "6.10.0")
foreach(_comp IN ITEMS Core Gui Widgets DBus Positioning)
    set(Qt6${_comp}_FOUND TRUE)
    if (NOT TARGET Qt6::${_comp})
        add_library(Qt6::${_comp} INTERFACE IMPORTED)
    endif()
    if (NOT TARGET Qt::${_comp})
        add_library(Qt::${_comp} ALIAS Qt6::${_comp})
    endif()
endforeach()
function(qt_standard_project_setup)
endfunction()
# Upstream's Qt browser is still declared, and nothing here builds it.
function(qt_add_executable target_name)
    add_executable(${target_name} ${ARGN})
endfunction()
