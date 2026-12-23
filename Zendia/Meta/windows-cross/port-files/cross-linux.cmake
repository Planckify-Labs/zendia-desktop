vcpkg_find_acquire_program(PERL)
set(BUILD_DIR "${CURRENT_BUILDTREES_DIR}/${TARGET_TRIPLET}-rel")
file(REMOVE_RECURSE "${BUILD_DIR}")
file(MAKE_DIRECTORY "${BUILD_DIR}")

vcpkg_execute_required_process(
    COMMAND "${PERL}" "${SOURCE_PATH}/Configure"
        "--config=${CMAKE_CURRENT_LIST_DIR}/cross-linux.conf"
        vc-win64a-linux-cross
        ${CONFIGURE_OPTIONS}
        "--prefix=${CURRENT_PACKAGES_DIR}"
        "--openssldir=etc/ssl"
        no-apps
        no-tests
        no-docs
    WORKING_DIRECTORY "${BUILD_DIR}"
    LOGNAME "configure-${TARGET_TRIPLET}-rel"
)

vcpkg_execute_required_process(
    COMMAND make -j${VCPKG_CONCURRENCY} build_libs
    WORKING_DIRECTORY "${BUILD_DIR}"
    LOGNAME "build-${TARGET_TRIPLET}-rel"
)

vcpkg_execute_required_process(
    COMMAND make install_dev
    WORKING_DIRECTORY "${BUILD_DIR}"
    LOGNAME "install-${TARGET_TRIPLET}-rel"
)

file(MAKE_DIRECTORY "${CURRENT_PACKAGES_DIR}/bin" "${CURRENT_PACKAGES_DIR}/lib")
file(GLOB _ossl_dlls "${BUILD_DIR}/libcrypto*.dll" "${BUILD_DIR}/libssl*.dll")
foreach(_dll IN LISTS _ossl_dlls)
    file(INSTALL "${_dll}" DESTINATION "${CURRENT_PACKAGES_DIR}/bin")
endforeach()
# Merge lib64/ into lib/ if multilib placed outputs under lib64/.
if(EXISTS "${CURRENT_PACKAGES_DIR}/lib64")
    file(GLOB _lib64_items "${CURRENT_PACKAGES_DIR}/lib64/*")
    foreach(_item IN LISTS _lib64_items)
        get_filename_component(_name "${_item}" NAME)
        if(NOT EXISTS "${CURRENT_PACKAGES_DIR}/lib/${_name}")
            file(RENAME "${_item}" "${CURRENT_PACKAGES_DIR}/lib/${_name}")
        endif()
    endforeach()
    file(REMOVE_RECURSE "${CURRENT_PACKAGES_DIR}/lib64")
endif()
foreach(_base IN ITEMS libcrypto libssl)
    if(EXISTS "${CURRENT_PACKAGES_DIR}/lib/${_base}.dll.a")
        file(RENAME "${CURRENT_PACKAGES_DIR}/lib/${_base}.dll.a" "${CURRENT_PACKAGES_DIR}/lib/${_base}.lib")
    elseif(EXISTS "${BUILD_DIR}/${_base}.dll.a")
        file(INSTALL "${BUILD_DIR}/${_base}.dll.a" DESTINATION "${CURRENT_PACKAGES_DIR}/lib" RENAME "${_base}.lib")
    elseif(EXISTS "${BUILD_DIR}/${_base}.lib")
        file(INSTALL "${BUILD_DIR}/${_base}.lib" DESTINATION "${CURRENT_PACKAGES_DIR}/lib")
    endif()
    file(REMOVE "${CURRENT_PACKAGES_DIR}/lib/${_base}.a")
endforeach()
file(REMOVE_RECURSE "${CURRENT_PACKAGES_DIR}/lib/pkgconfig" "${CURRENT_PACKAGES_DIR}/lib/cmake" "${CURRENT_PACKAGES_DIR}/lib/engines-3" "${CURRENT_PACKAGES_DIR}/lib/ossl-modules")
