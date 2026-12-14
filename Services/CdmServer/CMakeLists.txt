set(SOURCES
    CdmHost.cpp
    ConnectionFromClient.cpp
)

add_library(cdmserverservice STATIC ${SOURCES})
add_executable(CdmServer main.cpp)

if (LINUX)
    target_sources(CdmServer PRIVATE SandboxLinux.cpp)
else()
    target_sources(CdmServer PRIVATE SandboxStub.cpp)
endif()

add_dependencies(cdmserverservice
    generate_CdmClientEndpoint.h
    generate_CdmServerEndpoint.h
)

target_include_directories(cdmserverservice PRIVATE ${CMAKE_CURRENT_BINARY_DIR}/../..)
target_include_directories(cdmserverservice PRIVATE ${LADYBIRD_SOURCE_DIR}/Services/)
target_include_directories(CdmServer PRIVATE ${CMAKE_CURRENT_BINARY_DIR}/../..)
target_include_directories(CdmServer PRIVATE ${LADYBIRD_SOURCE_DIR}/Services/)

target_link_libraries(cdmserverservice PRIVATE LibCore LibIPC LibMediaClient LibMediaCodecs OpenSSL::Crypto ${CMAKE_DL_LIBS})
target_link_libraries(CdmServer PRIVATE cdmserverservice LibCore LibIPC LibMain LibMediaClient LibSandbox)

if (WIN32)
    ladybird_windows_bin(CdmServer CONSOLE)
endif()

set_target_properties(CdmServer PROPERTIES OUTPUT_NAME ladybird-cdm)
ladybird_sign_helper_process(CdmServer)
