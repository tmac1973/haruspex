H3=json.dumps(['3d','preview','textures','assets']); OFF=json.dumps(['preview','-textures','assets'])
CASES=[
 ('grass',None,['Draw a 32 px grass tile with 4 variants at tiles/grass.png, and a dirt path texture to match it at tiles/dirt.png.','Now the edge tiles between them, at tiles/edges.png.']),
 ('cobbles',None,['Draw a cobble floor at tiles/floor.png with moss only in the gaps between the stones.','Make the moss darker.']),
 ('wicker',None,['Draw a woven wicker texture at tiles/wicker.png.']),
 ('tree',H3,['Build a low-poly tree as tree.js with a real bark material on the trunk: draw the bark texture with its normal and roughness maps. Check it with check_3d and save tree.glb.']),
 ('crate',H3,['Build a rusty metal crate, 1 m on each side, as crate.js. Draw the rusty metal with the maps it needs. Check it with check_3d and save crate.glb.']),
 ('off',OFF,['Draw a 32 px grass tile at tiles/grass.png. If you have no tool that draws textures, say so and stop: write no script for it.']),
]
