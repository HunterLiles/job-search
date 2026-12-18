cmake_minimum_required(VERSION 4.5.0)
project(server C)

add_library(tomlc17 STATIC backend/tomlc17.c)
target_include_directories(tomlc17 PUBLIC backend)

add_executable(server backend/server.c)
